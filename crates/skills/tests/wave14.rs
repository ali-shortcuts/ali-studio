//! Wave 14 proof: converted seeds are really native and tested,
//! new hand-written skills compute known-correct results, new
//! variant families exist, and work needing rendering, speech
//! recognition, network or stored state still refuses honestly.

use serde_json::json;
use unified_skills::depth14::CONVERTED_TO_NATIVE_WAVE14;
use unified_skills::seed::default_registry;

#[test]
fn wave14_converted_seeds_are_native_tested_and_executable() {
    let registry = default_registry();
    assert_eq!(CONVERTED_TO_NATIVE_WAVE14.len(), 31);
    for id in CONVERTED_TO_NATIVE_WAVE14 {
        let skill = registry.get(id).unwrap_or_else(|| panic!("converted {id} missing"));
        let d = skill.descriptor();
        assert!(d.execution.is_native(), "{id} must be native after conversion");
        assert!(d.tested, "{id} must be tested");
        assert!(skill.executable(), "{id} must be executable with no adapters");
        assert!(d.tags.iter().any(|t| t == "converted-native"), "{id} labelled");
        let example = d.example_input.clone().expect("converted skill has example");
        let output = skill.execute(&example)
            .unwrap_or_else(|e| panic!("converted {id} failed on example: {e}"));
        assert!(output.get("result").is_some(), "{id} keeps args->result shape");
    }
    let report = registry.count_report();
    // Wave 13 baseline: 10,636 total / 10,487 native / 149 engine.
    // Wave 14: +36 hand-written +864 variants, 31 conversions.
    // Wave 15: +36 hand-written +630 variants, 45 conversions.
    assert_eq!(report.total, 10636 + 36 + 864 + 36 + 630 + 25); // + wave 16 hand-written
    assert_eq!(report.native, 10487 + 31 + 36 + 864 + 45 + 36 + 630 + 40 + 25);
    assert_eq!(report.engine_driven, 149 - 31 - 45 - 40);
    assert_eq!(report.descriptor_only, report.engine_driven);
    assert_eq!(report.executable, report.native);
    assert_eq!(report.tested, report.native);
    assert_eq!(report.by_engine["ali-studio"], 126 - 28 - 40 - 36);
    assert_eq!(report.by_engine["telegram"], 8 - 3 - 3);
    assert_eq!(report.by_engine["unified-media"], 1);
    for (family, expected) in [
        ("lower-third-svg", 192), ("calendar-svg", 240), ("clock-svg", 432),
    ] {
        assert_eq!(report.by_variant_family[family], expected, "family {family}");
    }
    // Hand-written = native - variants: 210 (w13) + 31 + 36 + 45 + 36.
    let variant_total: usize = report.by_variant_family.values().sum();
    assert_eq!(report.native - variant_total, 423);
    assert_eq!(report.handwritten_native, 423);
}

#[test]
fn rendering_recognition_and_state_work_still_refuses() {
    let registry = default_registry();
    for id in ["media.render", "media.ingest", "media.remotion-render",
               "media.whisperx", "media.kokoro-tts", "media.davinci-resolve",
               "telegram.chats", "telegram.status", "gateway.chat",
               "website.chat", "scanner.scan", "news.fetch"] {
        let skill = registry.get(id).unwrap_or_else(|| panic!("{id} missing"));
        assert!(!skill.descriptor().execution.is_native(), "{id} stays engine-driven");
        assert!(!skill.executable(), "{id} descriptor-only without adapter");
        let err = registry.call(id, &json!({"args": {}})).unwrap_err();
        assert_eq!(err.kind, "descriptor_only", "{id}");
    }
}

#[test]
fn wave14_conversion_spot_checks_are_real() {
    let registry = default_registry();

    let shorts = registry.call("media.shorts", &json!({"args": {
        "max_total_s": 90, "segments": [
            {"start_s": 10, "end_s": 55, "score": 0.9, "hook": "A"},
            {"start_s": 40, "end_s": 80, "score": 0.8, "hook": "overlap"},
            {"start_s": 120, "end_s": 160, "score": 0.7, "hook": "B"}]}})).unwrap();
    assert_eq!(shorts["result"]["clip_count"], 2);
    assert_eq!(shorts["result"]["total_s"], json!(85.0));
    assert_eq!(shorts["result"]["rendered"], json!(false));

    let retime = registry.call("media.retime", &json!({"args": {"segments": [
        {"start_s": 0, "end_s": 10, "speed": 1},
        {"start_s": 10, "end_s": 20, "speed": 0.5},
        {"start_s": 20, "end_s": 40, "speed": 2}]}})).unwrap();
    assert_eq!(retime["result"]["output_duration_s"], json!(40.0));

    let chatcut = registry.call("media.chatcut", &json!({"args": {
        "commands": "cut 0:10-0:25\ntitle Welcome\nbogus line here"}})).unwrap();
    assert_eq!(chatcut["result"]["op_count"], 2);
    assert_eq!(chatcut["result"]["errors"].as_array().unwrap().len(), 1);
    assert_eq!(chatcut["result"]["ops"][0]["end_s"], json!(25.0));

    let autosubs = registry.get("media.autosubs").unwrap();
    let example = autosubs.descriptor().example_input.clone().unwrap();
    let subs = autosubs.execute(&example).unwrap();
    assert_eq!(subs["result"]["cues"].as_array().unwrap().len(), 2);
    assert!(subs["result"]["srt"].as_str().unwrap().contains("Welcome to the shop"));

    let probe = registry.get("media.probe").unwrap();
    let example = probe.descriptor().example_input.clone().unwrap();
    let probed = probe.execute(&example).unwrap();
    assert_eq!(probed["result"]["video_streams"][0]["class"], "1080p");
    assert_eq!(probed["result"]["video_streams"][0]["fps"], json!(30.0));

    let farm = registry.call("media.export-farm", &json!({"args": {
        "duration_s": 600, "workers": 3, "chunk_s": 60}})).unwrap();
    assert_eq!(farm["result"]["chunk_count"], 10);
    assert_eq!(farm["result"]["estimated_makespan_s"], json!(240.0));

    // Evidence bundle chain verifies on export, and tampering shows.
    let bundle = registry.call("telegram.reporting-create", &json!({"args": {
        "subject": "@fake", "reason": "Impersonation",
        "evidence": [{"kind": "message", "text": "Send money", "timestamp_s": 1000}]}}))
        .unwrap();
    assert_eq!(bundle["result"]["sent"], json!(false));
    let exported = registry.call("telegram.reporting-export",
        &json!({"args": {"bundle": bundle["result"]}})).unwrap();
    assert_eq!(exported["result"]["chain_verified"], json!(true));
    let mut tampered = bundle["result"].clone();
    tampered["entries"][0]["text"] = json!("Edited later");
    let exported = registry.call("telegram.reporting-export",
        &json!({"args": {"bundle": tampered}})).unwrap();
    assert_eq!(exported["result"]["chain_verified"], json!(false));

    // Synthesized WAV is a real RIFF file ("UklGR" is base64 "RIF").
    let synth = registry.get("media.audio-synth").unwrap();
    let example = synth.descriptor().example_input.clone().unwrap();
    let wav = synth.execute(&example).unwrap();
    assert!(wav["result"]["wav_base64"].as_str().unwrap().starts_with("UklGR"));
    assert_eq!(wav["result"]["frames"], 11025);

    let graph = registry.call("media.node-graph", &json!({"args": {
        "nodes": [{"id": "a"}, {"id": "b"}, {"id": "c"}],
        "edges": [{"from": "a", "to": "b"}, {"from": "b", "to": "a"}]}})).unwrap();
    assert_eq!(graph["result"]["valid"], json!(false));
    assert_eq!(graph["result"]["cyclic_nodes"].as_array().unwrap().len(), 2);
}

#[test]
fn wave14_handwritten_spot_checks_are_real() {
    let registry = default_registry();

    let crc = registry.call("data.crc32", &json!({"text": "123456789"})).unwrap();
    assert_eq!(crc["result"]["crc32_hex"], "cbf43926");
    let adler = registry.call("data.adler32", &json!({"text": "Wikipedia"})).unwrap();
    assert_eq!(adler["result"]["adler32_hex"], "11e60398");
    let lev = registry.call("text.levenshtein",
        &json!({"a": "kitten", "b": "sitting"})).unwrap();
    assert_eq!(lev["result"]["distance"], 3);
    let roman = registry.call("data.roman-numeral", &json!({"number": 2026})).unwrap();
    assert_eq!(roman["result"]["roman"], "MMXXVI");
    let words = registry.call("data.number-words", &json!({"number": 1234})).unwrap();
    assert_eq!(words["result"]["words"], "one thousand two hundred thirty-four");
    let matrix = registry.call("math.matrix-multiply", &json!({
        "a": [[1, 2], [3, 4]], "b": [[5, 6], [7, 8]]})).unwrap();
    assert_eq!(matrix["result"]["product"], json!([[19.0, 22.0], [43.0, 50.0]]));
    let prime = registry.call("math.prime-check", &json!({"number": 360})).unwrap();
    assert_eq!(prime["result"]["is_prime"], json!(false));
    assert_eq!(prime["result"]["divisors"].as_array().unwrap().len(), 24);
    let week = registry.call("time.iso-week", &json!({"date": "2026-12-22"})).unwrap();
    assert_eq!(week["result"]["iso_week"], 52);
    assert_eq!(week["result"]["weekday"], 2);
    assert_eq!(week["result"]["week_monday"], "2026-12-21");
    let age = registry.call("time.age-calculate", &json!({
        "birth_date": "2000-06-15", "on_date": "2026-12-22"})).unwrap();
    assert_eq!(age["result"]["years"], 26);
    assert_eq!(age["result"]["months"], 6);
    assert_eq!(age["result"]["days"], 7);
    let glob = registry.call("code.glob-match", &json!({
        "pattern": "src/**/*.rs", "path": "src/media/render.rs"})).unwrap();
    assert_eq!(glob["result"]["matches"], json!(true));
    let glob = registry.call("code.glob-match", &json!({
        "pattern": "src/*.rs", "path": "src/media/render.rs"})).unwrap();
    assert_eq!(glob["result"]["matches"], json!(false));
    let semver = registry.call("code.semver-parse", &json!({
        "version": "1.2.3-beta.1+build5", "compare_to": "1.2.3"})).unwrap();
    assert_eq!(semver["result"]["comparison"], "less");
    let masked = registry.call("text.mask-sensitive", &json!({
        "text": "Mail ali@example.com or call +93 700 123 456 today"})).unwrap();
    let masked = masked["result"]["masked"].as_str().unwrap();
    assert!(masked.contains("a***@example.com"), "{masked}");
    assert!(!masked.contains("700 123"), "{masked}");

    // Variant spot checks.
    let cal = registry.call("calendar.month.february-2024-ocean", &json!({})).unwrap();
    assert_eq!(cal["applied"]["days_in_month"], 29);
    assert_eq!(cal["applied"]["first_weekday_monday0"], 3); // Thursday
    let clock = registry.call("clock.analog.h06m30-classic", &json!({})).unwrap();
    assert_eq!(clock["applied"]["hour_angle_deg"], json!(195.0));
    assert_eq!(clock["applied"]["minute_angle_deg"], json!(180.0));
    let third = registry.call(
        "overlay.lower-third.bottom-left-ocean-hd-bar-left",
        &json!({"name": "Sara", "role": "Teacher"})).unwrap();
    assert!(third["svg"].as_str().unwrap().contains("Sara"));
}
