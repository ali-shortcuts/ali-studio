//! Wave 16 proof: converted seeds are really native and tested,
//! new hand-written skills compute known-correct results, and
//! work needing decoding/rendering, speech recognition/TTS,
//! external editors, network, accounts or stored state still
//! refuses honestly as engine-driven.

use serde_json::json;
use unified_skills::depth16::CONVERTED_TO_NATIVE_WAVE16;
use unified_skills::seed::default_registry;

#[test]
fn wave16_converted_seeds_are_native_tested_and_executable() {
    let registry = default_registry();
    assert_eq!(CONVERTED_TO_NATIVE_WAVE16.len(), 40);
    for id in CONVERTED_TO_NATIVE_WAVE16 {
        let skill = registry.get(id).unwrap_or_else(|| panic!("converted {id} missing"));
        let d = skill.descriptor();
        assert!(d.execution.is_native(), "{id} must be native after conversion");
        assert!(d.tested, "{id} must be tested");
        assert!(skill.executable(), "{id} must be executable with no adapters");
        assert!(d.tags.iter().any(|t| t == "converted-native"), "{id} labelled");
        assert!(d.description.is_ascii(), "{id} description English/ASCII");
        let example = d.example_input.clone().expect("converted skill has example");
        let output = skill
            .execute(&example)
            .unwrap_or_else(|e| panic!("converted {id} failed on example: {e}"));
        assert!(output.get("result").is_some(), "{id} keeps args->result shape");
        assert_eq!(output["result"]["rendered"], json!(false), "{id} never claims rendering");
    }
    let report = registry.count_report();
    // Wave 15 baseline: 12,202 total / 12,129 native / 73 engine /
    // 358 hand-written / 11,771 variants.
    // Wave 16: +25 hand-written, 40 conversions, no new variants.
    assert_eq!(report.total, 12202 + 25);
    assert_eq!(report.native, 12129 + 40 + 25);
    assert_eq!(report.engine_driven, 73 - 40);
    assert_eq!(report.descriptor_only, report.engine_driven);
    assert_eq!(report.executable, report.native);
    assert_eq!(report.tested, report.native);
    assert_eq!(report.handwritten_native, 358 + 40 + 25);
    assert_eq!(report.variant_native, 11771);
    assert_eq!(report.handwritten_native + report.variant_native, report.native);
    assert_eq!(report.by_engine["ali-studio"], 58 - 36);
    assert_eq!(report.by_engine["unified-media"], 5 - 4);
    assert_eq!(report.by_engine["gateway"], 2);
    assert_eq!(report.by_engine["website"], 3);
    assert_eq!(report.by_engine["telegram"], 2);
    assert_eq!(report.by_engine["news"], 1);
    assert_eq!(report.by_engine["scanner"], 1);
    assert_eq!(report.by_engine["core"], 1);
}

#[test]
fn decoding_recognition_editor_and_state_work_still_refuses() {
    let registry = default_registry();
    for id in [
        "media.render", "media.remotion-render", "media.vawe-render",
        "media.transcribe-cpp", "media.transcribe-fast", "media.whisperx",
        "media.musetalk", "media.kokoro-tts", "media.lottie-render",
        "media.rive", "media.davinci-resolve", "media.avid", "media.vsdc",
        "media.ingest", "gateway.chat", "gateway.models", "website.chat",
        "website.sites", "website.snapshot", "news.fetch", "scanner.scan",
        "telegram.status", "telegram.chats", "core.status",
    ] {
        let skill = registry.get(id).unwrap_or_else(|| panic!("{id} missing"));
        assert!(!skill.descriptor().execution.is_native(), "{id} stays engine-driven");
        assert!(!skill.executable(), "{id} descriptor-only without adapter");
        let err = registry.call(id, &json!({"args": {}})).unwrap_err();
        assert_eq!(err.kind, "descriptor_only", "{id}");
    }
}

#[test]
fn wave16_conversion_spot_checks_are_real() {
    let registry = default_registry();

    let cut = registry.call("media.cut", &json!({"args": {"title": "Demo", "fps": 25,
        "clips": [{"name": "Intro", "source": "intro.mp4", "start_s": 0, "end_s": 4},
                  {"name": "Main", "source": "main.mp4", "start_s": 10, "end_s": 25}]}}))
        .unwrap();
    assert_eq!(cut["result"]["total_s"], json!(19.0));
    assert!(cut["result"]["edl"].as_str().unwrap()
        .contains("00:00:10:00 00:00:25:00 00:00:04:00 00:00:19:00"));

    let concat = registry.call("media.concat", &json!({"args": {"clips": [
        {"name": "A", "source": "a.mp4", "start_s": 0, "end_s": 10, "codec": "h264"},
        {"name": "B", "source": "b.mp4", "start_s": 0, "end_s": 5, "codec": "vp9"}]}}))
        .unwrap();
    assert_eq!(concat["result"]["stream_copy_ok"], json!(false));
    assert_eq!(concat["result"]["mode"], "re-encode-required");

    let caption = registry.call("media.caption", &json!({"args": {"shift_ms": 500,
        "srt": "1\n00:00:01,000 --> 00:00:03,000\nHello\n"}})).unwrap();
    assert!(caption["result"]["srt"].as_str().unwrap().contains("00:00:01,500"));
    assert!(caption["result"]["vtt"].as_str().unwrap().starts_with("WEBVTT"));
    assert_eq!(caption["result"]["plain_text"], "Hello");

    let loudness = registry.call("media.loudness", &json!({"args": {
        "measured_lufs": -23, "target_lufs": -14,
        "true_peak_dbtp": -6, "ceiling_dbtp": -1}})).unwrap();
    assert_eq!(loudness["result"]["applied_gain_db"], json!(5.0));
    assert_eq!(loudness["result"]["limited_by_peak"], json!(true));

    let scenes = registry.call("media.scene-detect", &json!({"args": {
        "threshold": 0.6, "min_gap_s": 1.0, "duration_s": 30,
        "scores": [[0, 0.9], [2, 0.8], [2.4, 0.95], [9, 0.7]]}})).unwrap();
    assert_eq!(scenes["result"]["cuts_s"], json!([2.0, 9.0]));
    assert_eq!(scenes["result"]["scene_count"], 3);

    let silence = registry.call("media.silence-trim", &json!({"args": {
        "duration_s": 30, "padding_s": 0, "silences": [[10, 18]]}})).unwrap();
    assert_eq!(silence["result"]["kept_s"], json!(22.0));
    assert_eq!(silence["result"]["removed_s"], json!(8.0));

    let shotcut = registry.call("media.shotcut", &json!({"args": {"title": "Demo",
        "clips": [{"name": "A", "source": "a.mp4", "start_s": 0, "end_s": 4}]}})).unwrap();
    assert!(shotcut["result"]["mlt_xml"].as_str().unwrap().contains("<mlt"));
    assert_eq!(shotcut["result"]["launched"], json!(false));

    let vse = registry.call("media.blender-vse", &json!({"args": {"title": "Demo",
        "clips": [{"name": "A", "source": "a.mp4", "start_s": 0, "end_s": 4}]}})).unwrap();
    assert!(vse["result"]["script"].as_str().unwrap().contains("new_movie"));
    assert!(vse["result"]["engine"].as_str().unwrap().contains("not native"));

    let exposure = registry.call("media.opentoonz",
        &json!({"args": {"drawings": 12, "hold_frames": 2, "fps": 24}})).unwrap();
    assert_eq!(exposure["result"]["total_frames"], 24);
    assert_eq!(exposure["result"]["total_s"], json!(1.0));

    let tween = registry.call("media.synfig", &json!({"args": {
        "easing": "ease-in", "sample_times_s": [1], "keyframes": [[0, 0], [2, 100]]}}))
        .unwrap();
    assert_eq!(tween["result"]["samples"][0]["value"], json!(25.0));

    let sprite = registry.call("media.aseprite", &json!({"args": {
        "frames": 10, "frame_width": 64, "frame_height": 64,
        "columns": 4, "padding": 2, "fps": 12}})).unwrap();
    assert_eq!(sprite["result"]["sheet_width"], 266);
    assert_eq!(sprite["result"]["sheet_height"], 200);

    let filler = registry.call("media.baocut", &json!({"args": {
        "duration_s": 20, "padding_s": 0, "words": [
            {"word": "welcome", "start_s": 0, "end_s": 1},
            {"word": "um", "start_s": 1, "end_s": 1.4},
            {"word": "today", "start_s": 1.4, "end_s": 2.2}]}})).unwrap();
    assert_eq!(filler["result"]["removed_words"].as_array().unwrap().len(), 1);
    assert_eq!(filler["result"]["removed_s"], json!(0.4));

    let repair = registry.call("media.repair", &json!({"args": {
        "container": "mp4", "duration_s": 120, "has_video": true,
        "has_audio": true, "index_present": false, "truncated": false}})).unwrap();
    assert_eq!(repair["result"]["strategy"], "remux-to-rebuild-index");
    assert_eq!(repair["result"]["repaired"], json!(false));

    let key = registry.call("media.virtual-bg", &json!({"args": {
        "key_rgb": [0, 200, 0], "sample_rgb": [0, 200, 0], "tolerance": 90}})).unwrap();
    assert_eq!(key["result"]["alpha"], json!(0.0));
    assert_eq!(key["result"]["classification"], "background");
}

#[test]
fn wave16_handwritten_spot_checks_are_real() {
    let registry = default_registry();

    let lev = registry.call("text.levenshtein-distance",
        &json!({"a": "kitten", "b": "sitting"})).unwrap();
    assert_eq!(lev["result"]["distance"], 3);
    let freq = registry.call("text.word-frequency",
        &json!({"text": "the shop sells tea and the shop sells rice", "top": 2})).unwrap();
    assert_eq!(freq["result"]["top"][0]["count"], 2);
    let csv = registry.call("data.csv-parse",
        &json!({"text": "name,price\nRice,120\n\"Tea, green\",80"})).unwrap();
    assert_eq!(csv["result"]["rows"][1]["name"], "Tea, green");
    let b64 = registry.call("data.base64-codec",
        &json!({"text": "shop", "mode": "encode"})).unwrap();
    assert_eq!(b64["result"]["encoded"], "c2hvcA==");
    let decoded = registry.call("data.base64-codec",
        &json!({"text": "c2hvcA==", "mode": "decode"})).unwrap();
    assert_eq!(decoded["result"]["decoded"], "shop");
    let compound = registry.call("finance.compound-interest",
        &json!({"principal": 10000, "rate_percent": 10, "years": 2})).unwrap();
    assert_eq!(compound["result"]["future_value"], json!(12100.0));
    let loan = registry.call("finance.loan-payment",
        &json!({"principal": 12000, "rate_percent": 0, "months": 12})).unwrap();
    assert_eq!(loan["result"]["monthly_payment"], json!(1000.0));
    let vat = registry.call("finance.vat-calculate",
        &json!({"amount": 110, "rate_percent": 10, "mode": "extract"})).unwrap();
    assert_eq!(vat["result"]["net"], json!(100.0));
    let date = registry.call("time.date-add-days",
        &json!({"date": "2026-12-22", "days": 10})).unwrap();
    assert_eq!(date["result"]["date"], "2027-01-01");
    let leap = registry.call("time.date-add-days",
        &json!({"date": "2024-02-28", "days": 1})).unwrap();
    assert_eq!(leap["result"]["date"], "2024-02-29");
    let contrast = registry.call("color.contrast-ratio",
        &json!({"foreground": "#000000", "background": "#ffffff"})).unwrap();
    assert_eq!(contrast["result"]["ratio"], json!(21.0));
    let semver = registry.call("code.semver-compare",
        &json!({"a": "1.2.0", "b": "1.10.0"})).unwrap();
    assert_eq!(semver["result"]["compare"], -1);
    let cron = registry.call("code.cron-next",
        &json!({"minute": "*/15", "hour": "9-17", "after_minutes": 600})).unwrap();
    assert_eq!(cron["result"]["next_times"][0], "10:15");
    let regression = registry.call("stats.linear-regression",
        &json!({"points": [[1, 2], [2, 4], [3, 6], [4, 8]]})).unwrap();
    assert_eq!(regression["result"]["slope"], json!(2.0));
    assert_eq!(regression["result"]["r_squared"], json!(1.0));
    let units = registry.call("science.unit-convert",
        &json!({"value": 100, "from": "c", "to": "f"})).unwrap();
    assert_eq!(units["result"]["value"], json!(212.0));
    let distance = registry.call("geo.haversine-distance", &json!({
        "lat1": 0, "lon1": 0, "lat2": 0, "lon2": 1})).unwrap();
    // One degree of longitude on the equator is about 111.195 km.
    let km = distance["result"]["distance_km"].as_f64().unwrap();
    assert!((km - 111.195).abs() < 0.01, "km {km}");
}
