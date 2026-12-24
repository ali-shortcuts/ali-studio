//! Wave 18 proof: the last 18 descriptor-only seeds are native
//! tested equivalents with honest not-performed flags, and the
//! default registry now has zero descriptor-only / engine-driven
//! skills. Live engine steps (network, recognition, rendering,
//! sending, scanning) are explicitly NOT claimed.

use serde_json::json;
use unified_skills::depth18::CONVERTED_TO_NATIVE_WAVE18;
use unified_skills::seed::default_registry;

#[test]
fn wave18_counts_zero_descriptor_only() {
    let registry = default_registry();
    let report = registry.count_report();
    assert_eq!(report.total, 12_227 + 6); // + wave 19 behavior
    assert_eq!(report.native, 12_227 + 6);
    assert_eq!(report.engine_driven, 0);
    assert_eq!(report.executable, 12_227 + 6);
    assert_eq!(report.descriptor_only, 0);
    assert!(report.descriptor_only_ids.is_empty());
    assert_eq!(report.tested, 12_227 + 6);
    assert_eq!(report.untested, 0);
    assert_eq!(report.handwritten_native, 438 + 18 + 6);
    assert_eq!(report.variant_native, 11_771);
    // 29+24+31+45+40+15 (waves 12-17) + 18 (wave 18).
    assert_eq!(report.converted_native, 184 + 18);
    assert!(report.by_engine.is_empty());
}

#[test]
fn wave18_converted_are_native_tested_and_honest() {
    let registry = default_registry();
    assert_eq!(CONVERTED_TO_NATIVE_WAVE18.len(), 18);
    for id in CONVERTED_TO_NATIVE_WAVE18 {
        let skill = registry.get(id).unwrap_or_else(|| panic!("{id} missing"));
        let d = skill.descriptor();
        assert!(d.execution.is_native(), "{id} native");
        assert!(d.tested && skill.executable(), "{id} tested/executable");
        assert!(d.tags.iter().any(|t| t == "converted-native"), "{id} labelled");
        assert!(d.description.is_ascii(), "{id} English/ASCII");
        let example = d.example_input.clone().expect("example input");
        let output = skill
            .execute(&example)
            .unwrap_or_else(|e| panic!("{id} failed on example: {e}"));
        let result = &output["result"];
        assert_eq!(result["native_core"], json!(true), "{id}");
        assert!(
            result["engine_step"].as_str().map(|s| !s.is_empty()).unwrap_or(false),
            "{id} names the remaining engine step"
        );
        // No live step is ever claimed performed.
        for flag in [
            "downloaded", "network_performed", "recognized", "diarized",
            "synthesized", "rendered", "launched", "sent", "fetched",
            "scanned", "listed_live", "probed_live", "captured_live",
            "connected_live",
        ] {
            if let Some(value) = result.get(flag) {
                assert_eq!(*value, json!(false), "{id} flag {flag} must be false");
            }
        }
    }
}

#[test]
fn wave18_known_answers_and_refusals() {
    let registry = default_registry();

    // Ingest picks the tallest format under the height cap.
    let ingest = registry
        .call("media.ingest", &json!({"args": {
            "url": "https://videos.example.com/watch?v=x", "max_height": 720,
            "formats": [{"id": "18", "height": 360, "ext": "mp4"},
                        {"id": "22", "height": 720, "ext": "mp4"},
                        {"id": "137", "height": 1080, "ext": "mp4"}]}}))
        .unwrap();
    assert_eq!(ingest["result"]["chosen_format"]["id"], json!("22"));
    assert_eq!(ingest["result"]["downloaded"], json!(false));
    // Credentials in URL and private hosts refuse.
    assert!(registry
        .call("media.ingest", &json!({"args": {"url": "https://user:pass@example.com/v"}}))
        .is_err());
    assert!(registry
        .call("media.ingest", &json!({"args": {"url": "http://127.0.0.1:8080/v"}}))
        .is_err());
    assert!(registry
        .call("news.fetch", &json!({"args": {"url": "file:///etc/passwd"}}))
        .is_err());

    // Transcript post-processing drops low confidence and merges.
    let transcript = registry
        .call("media.transcribe-cpp", &json!({"args": {"segments": [
            {"start_s": 0, "end_s": 2, "text": "Hello shop", "confidence": 0.9},
            {"start_s": 2.2, "end_s": 4, "text": "welcome in", "confidence": 0.9},
            {"start_s": 5, "end_s": 6, "text": "noise", "confidence": 0.1}]}}))
        .unwrap();
    assert_eq!(transcript["result"]["dropped_low_confidence"], json!(1));
    assert_eq!(transcript["result"]["transcript"], json!("Hello shop welcome in"));
    assert!(transcript["result"]["srt"].as_str().unwrap().contains("-->"));

    // WhisperX speaker share: A talks 4s, B talks 2s.
    let wx = registry
        .call("media.whisperx", &json!({"args": {"segments": [
            {"start_s": 0, "end_s": 4, "text": "long answer", "speaker": "A"},
            {"start_s": 4, "end_s": 6, "text": "short", "speaker": "B"}]}}))
        .unwrap();
    assert_eq!(wx["result"]["speakers"][0]["share"], json!(0.667));
    assert_eq!(wx["result"]["diarized"], json!(false));

    // Kokoro plan chunks and never claims audio.
    let tts = registry
        .call("media.kokoro-tts", &json!({"args": {
            "text": "One short line. Another line follows here today.",
            "max_chars": 30}}))
        .unwrap();
    assert_eq!(tts["result"]["synthesized"], json!(false));
    assert_eq!(tts["result"]["audio"], json!(null));
    assert!(tts["result"]["chunk_count"].as_u64().unwrap() >= 2);
    assert!(registry
        .call("media.kokoro-tts", &json!({"args": {"text": "hi", "speed": 9}}))
        .is_err());

    // Render plan duration and graph.
    let render = registry
        .call("media.render", &json!({"args": {"clips": [
            {"source": "a.mp4", "start_s": 0, "end_s": 4},
            {"source": "b.mp4", "start_s": 10, "end_s": 25}]}}))
        .unwrap();
    assert_eq!(render["result"]["total_duration_s"], json!(19.0));
    assert!(render["result"]["filter_graph"]
        .as_str()
        .unwrap()
        .contains("concat=n=2"));
    assert_eq!(render["result"]["rendered"], json!(false));

    // Gateway routing picks the cheaper capable healthy model.
    let chat = registry
        .call("gateway.chat", &json!({"args": {
            "prompt": "hello", "needs": ["chat"],
            "models": [
                {"id": "pricey", "capabilities": ["chat"], "healthy": true,
                 "input_micro_usd_per_1k": 900, "output_micro_usd_per_1k": 900},
                {"id": "cheap", "capabilities": ["chat"], "healthy": true,
                 "input_micro_usd_per_1k": 100, "output_micro_usd_per_1k": 100},
                {"id": "down", "capabilities": ["chat"], "healthy": false,
                 "input_micro_usd_per_1k": 1, "output_micro_usd_per_1k": 1}]}}))
        .unwrap();
    assert_eq!(chat["result"]["chosen_model"], json!("cheap"));
    assert_eq!(chat["result"]["sent"], json!(false));

    // Website fail-closed: unknown site errors, unmapped refuses.
    assert!(registry
        .call("website.chat", &json!({"args": {"site": "nope", "prompt": "hi"}}))
        .is_err());
    let refused = registry
        .call("website.chat", &json!({"args": {"site": "arena", "prompt": "hi"}}))
        .unwrap();
    assert_eq!(refused["result"]["dispatchable"], json!(false));
    assert_eq!(
        refused["result"]["refusal_reason"],
        json!("site_unmapped_fail_closed")
    );
    let sites = registry.call("website.sites", &json!({"args": {}})).unwrap();
    assert_eq!(sites["result"]["total"], json!(8));
    assert_eq!(sites["result"]["dispatchable"], json!(0));

    // Snapshot redacts password values.
    let snap = registry
        .call("website.snapshot", &json!({"args": {"nodes": [
            {"role": "textbox", "name": "Password", "value": "secret123",
             "input_type": "password"}]}}))
        .unwrap();
    assert_eq!(snap["result"]["values_redacted"], json!(1));
    assert!(!snap.to_string().contains("secret123"));

    // News document parse + dedupe + classify.
    let news = registry
        .call("news.fetch", &json!({"args": {
            "url": "https://news.example.com/feed.xml",
            "document": "<rss><channel>\
                <item><title>Gold market update</title><link>https://n.example/1</link></item>\
                <item><title>Gold market update</title><link>https://n.example/1</link></item>\
                </channel></rss>"}}))
        .unwrap();
    assert_eq!(news["result"]["item_count"], json!(1));
    assert_eq!(news["result"]["duplicates_removed"], json!(1));
    assert_eq!(news["result"]["items"][0]["category"], json!("economy"));
    assert_eq!(news["result"]["fetched"], json!(false));

    // Scanner triage ranks database exposure above https info.
    let scan = registry
        .call("scanner.scan", &json!({"args": {
            "target": "shop.example.com", "ports": [443, 3306],
            "probe_results": [{"port": 443, "open": true, "service": "https"},
                              {"port": 3306, "open": true, "service": "mysql"}]}}))
        .unwrap();
    assert_eq!(scan["result"]["findings"][0]["severity"], json!("high"));
    assert_eq!(scan["result"]["scanned"], json!(false));
    assert!(registry
        .call("scanner.scan", &json!({"args": {"target": "https://x.example/path"}}))
        .is_err());

    // Telegram token values are refused, never echoed.
    assert!(registry
        .call("telegram.status", &json!({"args": {"token": "123:abc"}}))
        .is_err());
    let tg = registry
        .call("telegram.chats", &json!({"args": {"type": "group", "chats": [
            {"id": 1, "title": "A", "type": "channel", "members": 9},
            {"id": 2, "title": "B", "type": "group", "members": 5}]}}))
        .unwrap();
    assert_eq!(tg["result"]["total_matching"], json!(1));

    // Core status verdict follows the worst section.
    let core = registry
        .call("core.status", &json!({"args": {
            "sections": {"gateway": "ok", "media": "degraded"}}}))
        .unwrap();
    assert_eq!(core["result"]["verdict"], json!("degraded"));
}
