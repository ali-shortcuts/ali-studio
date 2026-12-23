//! Wave 13 proof: animation-motion authoring conversions are
//! really native and tested, new depth skills compute real
//! results, new variant families exist, and renderer/external
//! editor work still refuses without an adapter.

use serde_json::json;
use unified_skills::depth13::CONVERTED_TO_NATIVE_WAVE13;
use unified_skills::seed::default_registry;

#[test]
fn wave13_converted_seeds_are_native_tested_and_executable() {
    let registry = default_registry();
    assert_eq!(CONVERTED_TO_NATIVE_WAVE13.len(), 24);
    for id in CONVERTED_TO_NATIVE_WAVE13 {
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
    // Wave 12 baseline: 9,640 total / 9,467 native / 173 engine.
    // Wave 13: +40 hand-written +956 variants, 24 conversions.
    // Wave 14: +36 hand-written +864 variants, 31 conversions.
    // Wave 15: +36 hand-written +630 variants, 45 conversions.
    assert_eq!(report.total, 9640 + 40 + 956 + 36 + 864 + 36 + 630 + 25); // + wave 16 hand-written
    assert_eq!(report.native, 9467 + 24 + 40 + 956 + 31 + 36 + 864 + 45 + 36 + 630 + 40 + 25);
    assert_eq!(report.engine_driven, 173 - 24 - 31 - 45 - 40);
    assert_eq!(report.descriptor_only, report.engine_driven);
    assert_eq!(report.executable, report.native);
    assert_eq!(report.tested, report.native);
    assert_eq!(report.by_engine["ali-studio"], 150 - 24 - 28 - 40 - 36);
    assert_eq!(report.by_engine["unified-media"], 1);
    for (family, expected) in [
        ("chart-svg", 288), ("css-animation", 192), ("icon-svg", 144),
        ("tone-wav", 108), ("pattern-svg", 144), ("table-format", 80),
    ] {
        assert_eq!(report.by_variant_family[family], expected, "family {family}");
    }
    // Hand-written = native - variants: 210 (w13) + 31 + 36 + 45 + 36.
    let variant_total: usize = report.by_variant_family.values().sum();
    assert_eq!(report.native - variant_total, 423);
    assert_eq!(report.handwritten_native, 423);
    assert_eq!(report.variant_native, variant_total);
}

#[test]
fn renderer_and_editor_work_still_refuses_without_adapter() {
    let registry = default_registry();
    // Rendering engines and external editors were not converted.
    for id in ["media.remotion-render", "media.lottie-render", "media.rive",
               "media.davinci-resolve", "media.avid", "media.vsdc",
               "media.render", "media.ingest", "gateway.chat", "website.chat"] {
        let skill = registry.get(id).unwrap_or_else(|| panic!("{id} missing"));
        assert!(!skill.descriptor().execution.is_native(), "{id} stays engine-driven");
        assert!(!skill.executable(), "{id} descriptor-only without adapter");
        let err = registry.call(id, &json!({"args": {}})).unwrap_err();
        assert_eq!(err.kind, "descriptor_only", "{id}");
    }
}

#[test]
fn wave13_spot_checks_are_real() {
    let registry = default_registry();

    // Converted authoring tools produce real artifacts.
    let lottie = registry.call("media.lottie-author", &json!({"args": {
        "title": "Welcome", "fps": 30, "duration_s": 2}})).unwrap();
    assert_eq!(lottie["result"]["lottie"]["v"], "5.7.4");
    assert_eq!(lottie["result"]["frame_count"], json!(60.0));
    assert_eq!(lottie["result"]["lottie"]["layers"].as_array().unwrap().len(), 2);

    let chart = registry.call("media.dataviz", &json!({"args": {
        "title": "Sales", "chart": "pie",
        "data": [{"label": "A", "value": 3}, {"label": "B", "value": 1}]}})).unwrap();
    assert!(chart["result"]["svg"].as_str().unwrap().contains("75.0%"));

    let route = registry.call("media.map-route", &json!({"args": {"points": [
        {"name": "Kabul", "lat": 34.53, "lon": 69.17},
        {"name": "Jalalabad", "lat": 34.43, "lon": 70.45}]}})).unwrap();
    let km = route["result"]["total_distance_km"].as_f64().unwrap();
    assert!((110.0..125.0).contains(&km), "Kabul-Jalalabad {km} km");

    let gsap = registry.call("media.gsap-timeline", &json!({"args": {"elements": [
        {"selector": "#title", "duration_s": 0.8, "y": 40}]}})).unwrap();
    assert!(gsap["result"]["code"].as_str().unwrap().contains("gsap.timeline"));

    // New hand-written families compute correct results.
    let cron = registry.call("code.cron-describe", &json!({
        "cron": "30 9 * * 1-5", "after": "2026-12-25T10:00", "count": 1})).unwrap();
    // 2026-12-25 is a Friday; next weekday 09:30 is Monday 2026-12-28.
    assert_eq!(cron["result"]["next_runs"][0], "2026-12-28T09:30");

    let expr = registry.call("math.expression",
        &json!({"expression": "(12 + 8) * sqrt(9) / 4"})).unwrap();
    assert_eq!(expr["result"]["value"], json!(15.0));

    let loan = registry.call("finance.loan", &json!({
        "principal": 100000, "annual_rate_percent": 12, "months": 12})).unwrap();
    let payment = loan["result"]["monthly_payment"].as_f64().unwrap();
    assert!((payment - 8884.88).abs() < 0.1, "payment {payment}");

    let date = registry.call("data.date-arithmetic", &json!({
        "date": "2026-12-22", "add_days": 10, "other": "2027-01-01"})).unwrap();
    assert_eq!(date["result"]["result_date"], "2027-01-01");
    assert_eq!(date["result"]["diff_days"], 10);

    let join = registry.call("data.table-join", &json!({
        "key": "id", "how": "left",
        "left": [{"id": 1, "name": "Ali"}, {"id": 2, "name": "Sara"}],
        "right": [{"id": 1, "city": "Kabul"}]})).unwrap();
    assert_eq!(join["result"]["row_count"], 2);
    assert_eq!(join["result"]["rows"][0]["city"], "Kabul");

    // Native PNG encode through unified-engines: real PNG magic.
    let png_skill = registry.get("image.png-encode-native").unwrap();
    let example = png_skill.descriptor().example_input.clone().unwrap();
    let png = png_skill.execute(&example).unwrap();
    assert_eq!(png["report"]["width"], 4);
    assert!(png["png_base64"].as_str().unwrap().starts_with("iVBORw0KGgo"));

    // Spectrum of the synthesized 440 Hz tone peaks at 440.
    let spectrum_skill = registry.get("audio.spectrum-native").unwrap();
    let example = spectrum_skill.descriptor().example_input.clone().unwrap();
    let spectrum = spectrum_skill.execute(&example).unwrap();
    let peak = spectrum["result"]["peaks"][0]["frequency_hz"].as_f64().unwrap();
    assert!((peak - 440.0).abs() < 6.0, "peak {peak}");

    // Variant spot checks.
    let tone = registry.call("audio.tone.a4-sine", &json!({})).unwrap();
    assert_eq!(tone["applied"]["frequency_hz"], json!(440.0));
    let css = registry.call("animation.css.fade-in-600ms-easing1-once", &json!({})).unwrap();
    assert!(css["css"].as_str().unwrap().contains("@keyframes kf-fade-in"));
    let table = registry.call("data.table.markdown-products-with-header", &json!({})).unwrap();
    assert!(table["table"].as_str().unwrap().contains("| Product | Price | Stock |"));
}
