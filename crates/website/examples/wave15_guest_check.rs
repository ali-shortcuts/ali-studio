//! Wave 15 website guest / fail-closed check (local only).
//!
//! Live guest proof was attempted only if a browser was already
//! open on CDP in this environment (one-browser rule: never launch
//! a second browser). Lane probe 2026-12-22: no Chrome/Edge/Firefox
//! process and CDP ports 9222/9223/9229/9515/9333 all closed, so
//! NO live proof is claimed and no browser was launched. This
//! binary opens no browser and makes no network request; it asserts
//! the fixture-proven dispatch/drift/clean-name table instead:
//! duckai+gemma guest-allowed (live_verified=false), six sites
//! refuse not_dispatched, unknown/transient drift never dispatches,
//! internal codes never render.
//!
//! Run: cargo run -j1 -p unified-website --example wave15_guest_check

use unified_website::drivers::{descriptors, dispatch_gate};
use unified_website::maps::{
    builtin_selector_map, candidate_dispatch_gate, evaluate_map_health, DriftGate,
    MapHealthTracker, SlotObservation,
};
use unified_website::model_display::{clean_visible_label, display_name};
use unified_website::one_browser::{parse_tab_list, pick_site_tab, tab_matches_site, TabTarget};

fn healthy_obs(site: &str) -> Vec<SlotObservation> {
    let map = builtin_selector_map(site).unwrap();
    unified_website::maps::selector_map_slots(&map)
        .into_iter()
        .filter(|(_, s)| s.is_some())
        .map(|(slot, _)| SlotObservation::new(slot, Some(if slot == "assistant" { 2 } else { 1 })))
        .collect()
}

fn main() {
    let mut checks: Vec<(String, bool)> = Vec::new();
    let mut check = |name: &str, ok: bool| checks.push((name.to_string(), ok));

    for d in descriptors() {
        let expect_ok = matches!(d.id, "duckai" | "gemma");
        check(&format!("dispatch_guest:{}", d.id),
            dispatch_gate(d.id, false).is_ok() == expect_ok);
        check(&format!("dispatch_claimed:{}", d.id),
            dispatch_gate(d.id, true).is_ok() == expect_ok);
        check(&format!("live_verified_false:{}", d.id), !d.live_verified);
        if let Err(e) = dispatch_gate(d.id, false) {
            check(&format!("refusal_not_dispatched:{}", d.id), e.not_dispatched);
        }
    }
    for id in ["deepseek", "g4f", "askai", "t3-chat", "infinall", "arena"] {
        check(&format!("candidate_gate_refuses:{id}"),
            candidate_dispatch_gate(id).is_err() && builtin_selector_map(id).is_none());
    }

    // Drift gate: only Healthy allows; Unknown/Transient retry
    // before the deadline and refuse at it.
    let healthy = evaluate_map_health("gemma", &healthy_obs("gemma")).unwrap();
    check("drift_healthy_allows", healthy.gate(false) == DriftGate::Allow);
    let mut obs = healthy_obs("gemma");
    obs.iter_mut().find(|o| o.slot == "send").unwrap().visible_matches = None;
    let unknown = evaluate_map_health("gemma", &obs).unwrap();
    check("drift_unknown_never_dispatches",
        unknown.gate(true) == DriftGate::Retry && unknown.gate(false) == DriftGate::Refuse);
    let mut tracker = MapHealthTracker::new(2);
    let mut bad = healthy_obs("duckai");
    bad.iter_mut().find(|o| o.slot == "composer").unwrap().visible_matches = Some(2);
    check("drift_transient_retries",
        tracker.observe("duckai", &bad).unwrap().gate(true) == DriftGate::Retry);
    check("drift_persistent_refuses",
        tracker.observe("duckai", &bad).unwrap().gate(true) == DriftGate::Refuse);
    check("drift_recovery_allows",
        tracker.observe("duckai", &healthy_obs("duckai")).unwrap().gate(false)
            == DriftGate::Allow);

    // Clean model names: separator-variant internal codes and
    // hyphenated placeholders/gates never render as names.
    let hex = "c".repeat(32);
    check("clean_separator_code",
        clean_visible_label(&format!("GPT-5 ui2 {hex}")).as_deref() == Some("GPT-5"));
    check("clean_code_only_fallback",
        display_name("arena", Some(&format!("ui2: {hex}")), None) == "Arena model");
    check("clean_hyphen_placeholder",
        display_name("gemma", Some("select-a-model"), None) == "Gemma AI model");

    // One-browser tab identity: mixed-case scheme reuses the tab;
    // drivable duplicate wins; smuggled ws URL rejected in list.
    check("tab_scheme_case", tab_matches_site("Https://duck.ai/", "duckai"));
    let tabs = vec![
        TabTarget { id: "a".into(), kind: "page".into(), title: String::new(),
            url: "https://duck.ai/".into(),
            web_socket_debugger_url: Some("ws://127.0.0.1:9222/devtools/page/a".into()) },
        TabTarget { id: "b".into(), kind: "page".into(), title: String::new(),
            url: "https://duck.ai/".into(), web_socket_debugger_url: None },
    ];
    check("tab_drivable_pick",
        pick_site_tab(&tabs, "duckai").map(|t| t.id.as_str()) == Some("a"));
    check("tab_list_ws_bounded",
        parse_tab_list(&format!(
            r#"[{{"id":"t","type":"page","url":"https://duck.ai/","webSocketDebuggerUrl":"ws://127.0.0.1/{}"}}]"#,
            "x".repeat(3000))).is_err());

    let all_ok = checks.iter().all(|(_, ok)| *ok);
    let out = serde_json::json!({
        "scenario": "wave15 website guest + fail-closed (fixture-proven, no browser, no network)",
        "live_proof": {
            "attempted": false,
            "blocker": "no browser already open on CDP in this environment (no Chrome/Edge/Firefox process; CDP ports 9222/9223/9229/9515/9333 closed); one-browser rule forbids launching a second browser, so live guest proof remains unproven",
            "live_verified": false,
        },
        "checks": checks.iter().map(|(n, ok)| serde_json::json!(
            {"name": n, "ok": ok})).collect::<Vec<_>>(),
        "all_ok": all_ok,
        "live_browser_proof_remaining": [
            "duckai guest turn in the one already-open browser on Ali's machine (tab reuse, picker, send tiers incl. Send/Ask drift, stop-detach + stable text; HTTP 418 observed/refused exactly, never resent/bypassed)",
            "gemma guest turn + follow-up in the same browser/profile",
            "real DOM drift check of the two builtin maps against current pages",
            "deepseek/arena manual sign-in by Ali, then live locator validation before any dispatch",
            "g4f/t3-chat reviewed mapping; askai/infinall owner gate decision",
        ],
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
    std::process::exit(if all_ok { 0 } else { 1 });
}
