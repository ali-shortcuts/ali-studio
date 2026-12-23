//! Wave 15 proof: converted seeds are really native and tested,
//! new hand-written skills compute known-correct results, new
//! variant families exist, and work needing rendering, speech
//! recognition, external editors, network, accounts or stored
//! state still refuses honestly as engine-driven.

use serde_json::json;
use unified_skills::depth15::CONVERTED_TO_NATIVE_WAVE15;
use unified_skills::seed::default_registry;

#[test]
fn wave15_converted_seeds_are_native_tested_and_executable() {
    let registry = default_registry();
    assert_eq!(CONVERTED_TO_NATIVE_WAVE15.len(), 45);
    for id in CONVERTED_TO_NATIVE_WAVE15 {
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
    // Wave 14 baseline: 11,536 total / 11,418 native / 118 engine /
    // 277 hand-written / 11,141 variants.
    // Wave 15: +36 hand-written +630 variants, 45 conversions.
    assert_eq!(report.total, 11536 + 36 + 630 + 25); // + wave 16 hand-written
    assert_eq!(report.native, 11418 + 45 + 36 + 630 + 40 + 25);
    assert_eq!(report.engine_driven, 118 - 45 - 40);
    assert_eq!(report.descriptor_only, report.engine_driven);
    assert_eq!(report.executable, report.native);
    assert_eq!(report.tested, report.native);
    assert_eq!(report.handwritten_native, 277 + 45 + 36 + 40 + 25);
    assert_eq!(report.variant_native, 11141 + 630);
    assert_eq!(report.handwritten_native + report.variant_native, report.native);
    assert_eq!(report.by_engine["ali-studio"], 98 - 40 - 36);
    assert_eq!(report.by_engine["telegram"], 5 - 3);
    assert!(!report.by_engine.contains_key("orchestration"),
        "both orchestration seeds converted");
    assert_eq!(report.by_engine["unified-media"], 1);
    assert_eq!(report.by_engine["gateway"], 2);
    assert_eq!(report.by_engine["website"], 3);
    for (family, expected) in [
        ("progress-bar-svg", 198), ("badge-svg", 144), ("waveform-bars-svg", 288),
    ] {
        assert_eq!(report.by_variant_family[family], expected, "family {family}");
    }
}

#[test]
fn rendering_recognition_editor_and_state_work_still_refuses() {
    let registry = default_registry();
    for id in ["media.render", "media.remotion-render", "media.whisperx",
               "media.kokoro-tts", "media.davinci-resolve", "media.ingest",
               "telegram.chats", "telegram.status", "gateway.chat",
               "gateway.models", "website.chat", "website.sites",
               "scanner.scan", "news.fetch", "core.status"] {
        let skill = registry.get(id).unwrap_or_else(|| panic!("{id} missing"));
        assert!(!skill.descriptor().execution.is_native(), "{id} stays engine-driven");
        assert!(!skill.executable(), "{id} descriptor-only without adapter");
        let err = registry.call(id, &json!({"args": {}})).unwrap_err();
        assert_eq!(err.kind, "descriptor_only", "{id}");
    }
}

#[test]
fn wave15_conversion_spot_checks_are_real() {
    let registry = default_registry();

    let cooking = registry.call("media.cooking", &json!({"args": {
        "title": "Palaw", "servings": 8, "base_servings": 4,
        "ingredients": [{"name": "Rice", "amount": 500, "unit": "g"}],
        "steps": ["Wash", "Steam"]}})).unwrap();
    assert_eq!(cooking["result"]["scaled_ingredients"][0]["amount"], json!(1000.0));
    assert_eq!(cooking["result"]["rendered"], json!(false));

    let fitness = registry.call("media.fitness", &json!({"args": {
        "exercises": [{"name": "Squats", "sets": 3, "reps": 12,
                       "seconds_per_rep": 2, "rest_s": 45}]}})).unwrap();
    // Work 72s + rest 90s = 162s total.
    assert_eq!(fitness["result"]["total_s"], json!(162.0));
    assert_eq!(fitness["result"]["work_s"], json!(72.0));

    let music = registry.call("media.music-video", &json!({"args": {
        "bpm": 120, "duration_s": 32, "beats_per_cut": 4}})).unwrap();
    assert_eq!(music["result"]["beat_s"], json!(0.5));
    assert_eq!(music["result"]["cut_count"], 15);

    let tracker = registry.call("media.tracker", &json!({"args": {
        "window": 1, "step_s": 0.5, "points": [
            {"t": 0, "x": 0, "y": 0}, {"t": 1, "x": 100, "y": 0}]}})).unwrap();
    assert_eq!(tracker["result"]["track"][1]["x"], json!(50.0));
    assert_eq!(tracker["result"]["track"][1]["velocity_px_s"], json!(100.0));

    let uncut = registry.call("media.uncut-edit", &json!({"args": {
        "duration_s": 120, "padding_s": 0, "silences": [
            {"start_s": 10, "end_s": 18}, {"start_s": 60, "end_s": 63}]}})).unwrap();
    assert_eq!(uncut["result"]["removed_s"], json!(11.0));
    assert_eq!(uncut["result"]["kept_s"], json!(109.0));

    let docscan = registry.call("media.docscan", &json!({"args": {
        "corners": [{"x": 920, "y": 640}, {"x": 110, "y": 90},
                    {"x": 90, "y": 660}, {"x": 890, "y": 70}]}})).unwrap();
    assert_eq!(docscan["result"]["ordered_corners"][0], json!({"x": 110.0, "y": 90.0}));

    let color_audio = registry.call("media.color-audio", &json!({"args": {
        "measured_lufs": -23, "target_lufs": -14, "true_peak_db": -6}})).unwrap();
    // Wanted +9 dB, headroom to -1 dBTP is 5 dB.
    assert_eq!(color_audio["result"]["audio_gain_db"], json!(5.0));
    assert_eq!(color_audio["result"]["gain_limited_by_peak"], json!(true));

    let stream = registry.call("media.live-stream", &json!({"args": {
        "upload_mbps": 12, "segments": ["Intro", "Demo"]}})).unwrap();
    assert_eq!(stream["result"]["bitrate_ladder"][0]["height"], 1080);
    assert_eq!(stream["result"]["broadcast"], json!(false));
    let slow = registry.call("media.live-stream", &json!({"args": {
        "upload_mbps": 0.5, "segments": ["Intro"]}}));
    assert!(slow.is_err(), "too-slow uplink refused, not faked");

    let transition = registry.call("telegram.reporting-set-status", &json!({"args": {
        "report": {"id": "r1", "status": "draft"}, "new_status": "submitted"}}));
    assert!(transition.is_err(), "draft -> submitted must be refused");
    let ok = registry.call("telegram.reporting-set-status", &json!({"args": {
        "report": {"id": "r1", "status": "ready"}, "new_status": "submitted"}})).unwrap();
    assert_eq!(ok["result"]["persisted"], json!(false));

    let recall = registry.call("orchestration.memory-recall", &json!({"args": {
        "query": "supplier monday",
        "memories": [{"text": "Shop opens at 8", "tags": ["shop"]},
                     {"text": "Supplier delivers on Mondays", "tags": ["supplier"]}]}}))
        .unwrap();
    assert_eq!(recall["result"]["count"], 1);
    assert_eq!(recall["result"]["fetched"], json!(false));
}

#[test]
fn wave15_handwritten_spot_checks_are_real() {
    let registry = default_registry();

    let morse = registry.call("text.morse-codec",
        &json!({"text": "SOS", "mode": "encode"})).unwrap();
    assert_eq!(morse["result"]["morse"], "... --- ...");
    let decoded = registry.call("text.morse-codec",
        &json!({"text": "... --- ...", "mode": "decode"})).unwrap();
    assert_eq!(decoded["result"]["decoded"], "sos");
    let caesar = registry.call("text.caesar-cipher",
        &json!({"text": "Hello", "shift": 3})).unwrap();
    assert_eq!(caesar["result"]["ciphertext"], "Khoor");
    let luhn = registry.call("data.luhn-check",
        &json!({"text": "4242424242424242"})).unwrap();
    assert_eq!(luhn["result"]["valid"], json!(true));
    assert_eq!(luhn["result"]["expected_check_digit"], 2);
    let isbn = registry.call("data.isbn-validate",
        &json!({"text": "978-3-16-148410-0"})).unwrap();
    assert_eq!(isbn["result"]["valid"], json!(true));
    let iban = registry.call("data.iban-validate",
        &json!({"text": "DE89 3704 0044 0532 0130 00"})).unwrap();
    assert_eq!(iban["result"]["valid"], json!(true));
    let rle = registry.call("data.run-length-codec",
        &json!({"text": "aaabbbbc", "mode": "encode"})).unwrap();
    assert_eq!(rle["result"]["encoded"], "3a4b1c");
    let quad = registry.call("math.quadratic-solve",
        &json!({"a": 1, "b": -5, "c": 6})).unwrap();
    assert_eq!(quad["result"]["real_roots"], json!([2.0, 3.0]));
    let tri = registry.call("math.triangle-geometry",
        &json!({"a": 3, "b": 4, "c": 5})).unwrap();
    assert_eq!(tri["result"]["area"], json!(6.0));
    assert_eq!(tri["result"]["angle_kind"], "right");
    let comb = registry.call("math.combinatorics",
        &json!({"n": 10, "r": 3})).unwrap();
    assert_eq!(comb["result"]["combinations"], 120);
    assert_eq!(comb["result"]["permutations"], 720);
    let pct = registry.call("stats.percentile", &json!({
        "numbers": [10, 20, 30, 40, 50, 60, 70, 80, 90, 100], "p": 90})).unwrap();
    assert_eq!(pct["result"]["value"], json!(91.0));
    assert_eq!(pct["result"]["median"], json!(55.0));
    let tax = registry.call("finance.tax-calculate", &json!({
        "income": 50000, "brackets": [
            {"up_to": 10000, "rate_percent": 0},
            {"up_to": 30000, "rate_percent": 10},
            {"rate_percent": 20}]})).unwrap();
    assert_eq!(tax["result"]["tax"], json!(6000.0));
    let tz = registry.call("time.timezone-convert", &json!({
        "time": "09:00", "from_offset_minutes": 270,
        "to_offset_minutes": 60})).unwrap();
    assert_eq!(tz["result"]["time"], "05:30");
    assert_eq!(tz["result"]["day_shift"], 0);
    let compass = registry.call("geo.compass-direction",
        &json!({"bearing_deg": 225})).unwrap();
    assert_eq!(compass["result"]["direction"], "SW");
    let tempo = registry.call("audio.tempo-from-taps",
        &json!({"taps_s": [0.0, 0.5, 1.0, 1.5]})).unwrap();
    assert_eq!(tempo["result"]["bpm"], json!(120.0));

    // Variant spot checks.
    let bar = registry.call("overlay.progress-bar.bottom-ocean-p50",
        &json!({"label": "Export"})).unwrap();
    assert_eq!(bar["applied"]["fill_width_px"], json!(512.0));
    assert!(bar["svg"].as_str().unwrap().contains("Export 50%"));
    let badge = registry.call("overlay.badge.pill-sunset-large-outlined",
        &json!({"text": "SALE"})).unwrap();
    assert!(badge["svg"].as_str().unwrap().contains("SALE"));
    let wave = registry.call("overlay.waveform-bars.n16-ocean-mirror-s1",
        &json!({})).unwrap();
    assert_eq!(wave["applied"]["heights"].as_array().unwrap().len(), 16);
}
