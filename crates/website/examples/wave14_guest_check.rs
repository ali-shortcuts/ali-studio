//! Wave 14 website guest-readiness / fail-closed check (local only).
//!
//! Code-level proof only — this binary opens NO browser and makes NO
//! network request. It asserts the exact dispatch table the live
//! browser path would obey: duckai + gemma are the only guest sites
//! allowed past the gate (reviewed builtin maps, still
//! `live_verified=false` in this Rust tool); deepseek/arena/g4f/
//! t3-chat/askai/infinall refuse with `not_dispatched=true` whether
//! or not a caller claims sign-in; unknown sites refuse. It also
//! pins the one-browser rules as pure decisions: attach to the
//! already-open browser, never launch a second, reuse the site's
//! existing tab, create a tab only when none exists.
//!
//! Run: cargo run -j1 -p unified-website --example wave14_guest_check
//! Exit code 0 only if every assertion holds. Prints one JSON object.

use unified_website::drivers::{descriptors, dispatch_gate, require_mapped, AccessKind, MappingStatus};
use unified_website::maps::{builtin_selector_map, candidate_dispatch_gate, candidate_maps, validate_candidate_maps, validate_selector_map};
use unified_website::one_browser::{decide_launch, launch_args, plan_tab, LaunchDecision, OneBrowserConfig, TabPlan, TabTarget};

fn tab(id: &str, url: &str) -> TabTarget {
    TabTarget {
        id: id.into(), kind: "page".into(), title: String::new(),
        url: url.into(),
        web_socket_debugger_url: Some("ws://127.0.0.1/devtools/page/x".into()),
    }
}

fn main() {
    let mut checks: Vec<(String, bool, String)> = Vec::new();
    let mut check = |name: &str, ok: bool, detail: String| {
        checks.push((name.to_string(), ok, detail));
    };

    let mut rows = Vec::new();
    for d in descriptors() {
        let guest = dispatch_gate(d.id, false);
        let claimed = dispatch_gate(d.id, true);
        let expect_ok = matches!(d.id, "duckai" | "gemma");
        check(&format!("dispatch:{}:guest", d.id), guest.is_ok() == expect_ok,
            format!("{:?}", guest.as_ref().map(|_| "allowed").map_err(|e| e.code)));
        check(&format!("dispatch:{}:claimed_signed_in", d.id), claimed.is_ok() == expect_ok,
            format!("{:?}", claimed.as_ref().map(|_| "allowed").map_err(|e| e.code)));
        if let Err(e) = &guest {
            check(&format!("refusal_not_dispatched:{}", d.id), e.not_dispatched,
                e.code.to_string());
        }
        check(&format!("live_verified_false:{}", d.id), !d.live_verified,
            "no site claims live verification in this Rust tool".into());
        let map = builtin_selector_map(d.id);
        check(&format!("builtin_map_presence:{}", d.id), map.is_some() == expect_ok,
            format!("mapped={:?} access={:?}", d.status, d.access));
        if let Some(m) = &map {
            check(&format!("builtin_map_validates:{}", d.id),
                validate_selector_map(d.id, m).is_ok(),
                format!("{:?}", validate_selector_map(d.id, m)));
        }
        rows.push(serde_json::json!({
            "id": d.id, "label": d.label, "url": d.documented_url,
            "status": format!("{:?}", d.status), "access": format!("{:?}", d.access),
            "guest_dispatch": guest.as_ref().map(|_| "allowed".to_string())
                .unwrap_or_else(|e| format!("refused:{}", e.code)),
            "live_verified": d.live_verified,
            "fail_closed_reason": d.fail_closed_reason,
        }));
    }
    // Shape of the table itself: 8 sites, 2 guest-mapped, 1 login-gated
    // structural (deepseek), 5 fail-closed.
    let guest_mapped = descriptors().iter()
        .filter(|d| d.status == MappingStatus::Mapped && d.access == AccessKind::Guest).count();
    let fail_closed = descriptors().iter()
        .filter(|d| d.status == MappingStatus::FailClosed).count();
    check("table_shape", descriptors().len() == 8 && guest_mapped == 2 && fail_closed == 5,
        format!("sites=8 guest_mapped={guest_mapped} fail_closed={fail_closed}"));
    check("require_mapped_unknown_refuses", require_mapped("nope").is_err(), String::new());
    check("dispatch_unknown_refuses",
        dispatch_gate("nope", true).map_err(|e| e.code) == Err("UNKNOWN_SITE"), String::new());

    // Candidate evidence enables nothing.
    check("candidate_maps_six", candidate_maps().len() == 6, String::new());
    check("candidate_maps_validate", validate_candidate_maps().is_ok(),
        format!("{:?}", validate_candidate_maps()));
    for c in candidate_maps() {
        check(&format!("candidate_gate_refuses:{}", c.site),
            candidate_dispatch_gate(c.site).is_err() && !c.chat_mapped
                && c.dispatch_fail_closed && !c.live_verified,
            format!("status={:?}", c.status));
    }

    // One-browser pure decisions.
    check("launch_attach_when_alive",
        decide_launch(true, None, false) == LaunchDecision::Attach, String::new());
    check("launch_wait_when_child_alive",
        decide_launch(false, Some(true), false) == LaunchDecision::WaitForExisting, String::new());
    check("launch_wait_when_lock_held",
        decide_launch(false, Some(false), true) == LaunchDecision::WaitForExisting, String::new());
    check("launch_only_when_nothing_runs",
        decide_launch(false, Some(false), false) == LaunchDecision::Launch, String::new());
    let cfg = OneBrowserConfig::default_for(std::path::Path::new("/tmp/wave14-one-browser"));
    let args = launch_args(&cfg);
    check("launch_args_loopback_persistent_no_weakening",
        args.iter().any(|a| a == "--remote-debugging-address=127.0.0.1")
            && args.iter().any(|a| a.starts_with("--user-data-dir="))
            && !args.iter().any(|a| a.contains("disable-web-security")
                || a.contains("AutomationControlled") || a.contains("headless")),
        format!("{args:?}"));

    // Tab planning: reuse existing site tab; create only when absent;
    // a remembered tab on a sign-in host is still the site's tab.
    let tabs = vec![tab("t1", "https://duck.ai/"), tab("t2", "https://example.com/")];
    check("tab_reuse_existing",
        matches!(plan_tab(&tabs, "duckai", None), Ok(TabPlan::Reuse(t)) if t.id == "t1"),
        String::new());
    check("tab_create_only_when_absent",
        matches!(plan_tab(&tabs, "gemma", None), Ok(TabPlan::Create { .. })), String::new());
    let signin = vec![tab("t9", "https://accounts.google.com/signin")];
    check("tab_remembered_signin_tab_preserved",
        matches!(plan_tab(&signin, "arena", Some("t9")), Ok(TabPlan::Reuse(t)) if t.id == "t9"),
        String::new());

    let all_ok = checks.iter().all(|(_, ok, _)| *ok);
    let out = serde_json::json!({
        "scenario": "wave14 website guest-readiness + fail-closed (code only, no browser, no network)",
        "sites": rows,
        "checks": checks.iter().map(|(n, ok, d)| serde_json::json!(
            {"name": n, "ok": ok, "detail": d})).collect::<Vec<_>>(),
        "all_ok": all_ok,
        "live_browser_proof_remaining": [
            "duckai guest turn in the one already-open browser (tab reuse, model picker, send, stop-detach + 300ms stable text); Duck.ai HTTP 418 on this network must be observed/refused exactly, never resent or bypassed",
            "gemma guest turn + follow-up in the same browser/profile (picker, final-answer selector, completion)",
            "deepseek/arena: Ali manual sign-in in his tab, then live surface/locator validation before any dispatch is enabled",
            "g4f/t3-chat: reviewed assistant/completion/picker mapping on the live page (t3 hCaptcha is stop/report, never bypass)",
            "askai/infinall: explicit owner decision on signup/trial/Terms gate before any mapping",
            "real DOM drift check of the two builtin maps against current pages",
        ],
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
    std::process::exit(if all_ok { 0 } else { 1 });
}
