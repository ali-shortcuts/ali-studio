//! Wave 12 proof: converted seeds are really native and tested,
//! new depth skills compute real results, and what must stay
//! engine-driven still refuses without an adapter.

use serde_json::json;
use unified_skills::depth::CONVERTED_TO_NATIVE;
use unified_skills::seed::default_registry;

#[test]
fn converted_seeds_are_native_tested_and_executable() {
    let registry = default_registry();
    assert_eq!(CONVERTED_TO_NATIVE.len(), 29);
    for id in CONVERTED_TO_NATIVE {
        let skill = registry.get(id).unwrap_or_else(|| panic!("converted {id} missing"));
        let d = skill.descriptor();
        assert!(d.execution.is_native(), "{id} must be native after conversion");
        assert!(d.tested, "{id} must be tested");
        assert!(skill.executable(), "{id} must be executable with no adapters");
        let example = d.example_input.clone().expect("converted skill has example");
        let output = skill.execute(&example)
            .unwrap_or_else(|e| panic!("converted {id} failed on example: {e}"));
        assert!(output.get("result").is_some(), "{id} keeps args->result shape");
    }
    let report = registry.count_report();
    // Wave 11 baseline was 7,283 total / 7,081 native / 202 engine.
    assert!(report.total > 7283, "total {}", report.total);
    assert!(report.native > 7081, "native {}", report.native);
    // Wave 13 converted 24 more seeds after wave 12.
    assert_eq!(report.engine_driven, 202 - CONVERTED_TO_NATIVE.len() - 24 - 31 - 45 - 40); // wave 13 + 14 + 15 + 16 conversions
    assert_eq!(report.descriptor_only, report.engine_driven);
    assert_eq!(report.executable, report.native);
    assert_eq!(report.tested, report.native);
    assert_eq!(report.by_engine["ali-studio"], 22); // 150 - 24 w13 - 28 w14 - 40 w15 - 36 w16 media conversions
    assert_eq!(report.by_engine["unified-media"], 1);
    // New variant families are broken out, not hidden in the total.
    for family in [
        "easing-keyframes", "spring-motion", "color-palette", "layout-grid",
        "beat-grid", "crop-rect", "audio-compressor", "audio-filter",
        "video-restore-filter", "hue-rotate", "ken-burns", "storyboard-grid",
        "music-theory", "retry-backoff", "karaoke-style",
    ] {
        assert!(report.by_variant_family[family] > 0, "family {family} present");
    }
}

#[test]
fn engine_bound_work_still_refuses_without_adapter() {
    let registry = default_registry();
    // Browser/network/state/render work was not converted or faked.
    for id in ["gateway.chat", "website.chat", "news.fetch", "scanner.scan",
               "media.ingest", "media.render", "media.whisperx",
               "telegram.chats", "core.status"] {
        let skill = registry.get(id).unwrap_or_else(|| panic!("{id} missing"));
        assert!(!skill.descriptor().execution.is_native(), "{id} stays engine-driven");
        assert!(!skill.executable(), "{id} descriptor-only without adapter");
        let err = registry.call(id, &json!({"args": {}})).unwrap_err();
        assert_eq!(err.kind, "descriptor_only", "{id}");
    }
}

#[test]
fn converted_and_depth_spot_checks_are_real() {
    let registry = default_registry();

    let news = registry.call("news.parse", &json!({"args": {
        "xml": "<rss><channel><item><title>Road &amp; bridge open</title>\
                <link>https://example.test/a</link></item></channel></rss>"}})).unwrap();
    assert_eq!(news["result"]["items"][0]["title"], "Road & bridge open");

    let verify = registry.call("orchestration.verify", &json!({"args": {
        "value": {"width": 1920},
        "criteria": [{"path": "width", "op": "gte", "expected": 1280}]}})).unwrap();
    assert_eq!(verify["result"]["verified"], json!(true));

    let dry = registry.call("telegram.automation-dry-run", &json!({"args": {
        "text": "buy followers now",
        "rules": [{"name": "spam", "contains": "buy followers",
                   "action": "flag-for-review"}]}})).unwrap();
    assert_eq!(dry["result"]["sent"], json!(false));
    assert_eq!(dry["result"]["fired"][0]["rule"], "spam");

    let cidr = registry.call("scanner.cidr", &json!({"cidr": "192.168.1.10/24"})).unwrap();
    assert_eq!(cidr["result"]["network"], "192.168.1.0");
    assert_eq!(cidr["result"]["usable_hosts"], 254);

    let scam = registry.call("telegram.scam-score", &json!({
        "text": "Guaranteed profit, double your bitcoin, act now"})).unwrap();
    assert!(scam["score"]["score"].as_i64().unwrap() >= 50);

    let easing = registry.call("animation.easing.cubic-out-800ms-24fps", &json!({})).unwrap();
    let frames = easing["keyframes"].as_array().unwrap();
    assert_eq!(frames.first().unwrap()["value"], json!(0.0));
    assert_eq!(frames.last().unwrap()["value"], json!(1.0));

    let palette = registry.call("color.palette.triadic-h0-vivid", &json!({})).unwrap();
    assert_eq!(palette["palette"].as_array().unwrap().len(), 4);

    // Native WAV analysis through unified-engines: the example is
    // a real 440 Hz tone, peak about 0.5.
    let wav_skill = registry.get("audio.wav-analyze").unwrap();
    let example = wav_skill.descriptor().example_input.clone().unwrap();
    let analysis = wav_skill.execute(&example).unwrap();
    let peak = analysis["analysis"]["peak"].as_f64().unwrap();
    assert!((peak - 0.5).abs() < 0.02, "peak {peak}");
    assert_eq!(analysis["analysis"]["sample_rate"], 8000);

    // Native image thumbnail: 4x2 PPM fits into 2x2 as 2x1.
    let thumb_skill = registry.get("image.thumbnail-native").unwrap();
    let example = thumb_skill.descriptor().example_input.clone().unwrap();
    let thumb = thumb_skill.execute(&example).unwrap();
    assert_eq!(thumb["report"]["width"], 2);
    assert_eq!(thumb["report"]["height"], 1);

    // Compressed-format honesty: JPEG bytes are refused natively.
    let err = registry.call("image.analyze-native",
        &json!({"image_base64": "/9j/4AAQ"})).unwrap_err();
    assert!(err.message.contains("engine-driven"), "{}", err.message);
}
