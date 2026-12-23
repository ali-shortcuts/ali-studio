//! Measurable skill count + live demos for the native skill
//! registry. `--json` prints only the count report as JSON (for
//! tests-live evidence); otherwise prints the human summary, a
//! search demo, and the make-video pipeline dry-run + run summary.

use serde_json::json;
use unified_skills::seed::{default_registry, make_video_pipeline};
use unified_skills::{dry_run, run_pipeline, SearchFilter, VecSink};

fn main() {
    let registry = default_registry();
    let report = registry.count_report();
    if std::env::args().any(|a| a == "--sample-filters") {
        // One representative filter graph per variant family, for
        // tests-live to run through the real ffmpeg binary.
        let mut seen = std::collections::HashSet::new();
        for skill in registry.skills() {
            let d = skill.descriptor();
            let Some(family) = &d.variant_family else { continue };
            if !seen.insert(family.clone()) {
                continue;
            }
            let output = skill.execute(d.example_input.as_ref().unwrap()).unwrap();
            if let Some(graph) = output.get("filter_graph").and_then(|v| v.as_str()) {
                println!("{family}\t{}\t{graph}", d.id);
            } else if let Some(graph) = output.get("video_filter").and_then(|v| v.as_str()) {
                println!("{family}\t{}\t{graph}", d.id);
            }
        }
        return;
    }
    if std::env::args().any(|a| a == "--json") {
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
        return;
    }
    for line in report.summary_lines() {
        println!("{line}");
    }
    println!("\ncategories:");
    for (category, n) in &report.by_category {
        println!("  {category}: {n}");
    }

    println!("\nsearch \"caption bottom-center yellow\" (top 5):");
    let filter = SearchFilter { tested_only: true, ..Default::default() };
    for d in registry.search("caption bottom-center yellow", &filter).iter().take(5) {
        println!("  {} [{}]", d.id, d.execution.label());
    }

    let pipeline = make_video_pipeline();
    let runtime = json!({
        "script": {
            "topic": "building a shop database in Excel",
            "points": ["plan the tables", "enter products", "record sales", "see totals"],
            "target_seconds": 240
        },
        "publish": {
            "topic": "building a shop database in Excel",
            "points": ["plan the tables", "enter products", "record sales", "see totals"]
        }
    });
    // Dry-run needs the runtime-fed required inputs, so validate
    // with them; a bare dry_run() would honestly report the missing
    // topic instead of inventing one.
    match unified_skills::validate_pipeline(&registry, &pipeline, &runtime) {
        Ok(plan) => {
            println!(
                "\nmake-video dry-run: {} step(s), {} native, {} engine-driven, {} descriptor-only",
                plan.steps.len(),
                plan.native_steps,
                plan.engine_driven_steps,
                plan.descriptor_only_steps
            );
            for step in &plan.steps {
                println!("  {} -> {} [{}]", step.node, step.skill_id, step.execution);
            }
        }
        Err(errors) => {
            eprintln!("make-video validation failed: {}", errors.join("; "));
            std::process::exit(1);
        }
    }
    let _ = dry_run; // bare dry-run stays available for fully-static pipelines

    let mut sink = VecSink::default();
    match run_pipeline(&registry, &pipeline, &runtime, &mut sink) {
        Ok(run) => {
            let scenes = run.outputs["scenes"]["scenes"].as_array().map(|a| a.len()).unwrap_or(0);
            let cues = run.outputs["captions"]["cues"].as_array().map(|a| a.len()).unwrap_or(0);
            let qc = &run.outputs["qc"]["qc"];
            println!(
                "\nmake-video run: {} node(s) exactly once, {scenes} scene(s), {cues} caption cue(s), \
                 QC {}/{} checks passed, {} monitor event(s)",
                run.outputs.len(),
                qc["passed"],
                qc["total"],
                run.events.len()
            );
            println!(
                "render manifest output: {} (rendered: {})",
                run.outputs["manifest"]["render_manifest"]["output"],
                run.outputs["manifest"]["render_manifest"]["rendered"]
            );
        }
        Err(failure) => {
            eprintln!(
                "make-video run failed at '{}': {}",
                failure.failed_node, failure.error
            );
            std::process::exit(1);
        }
    }
}
