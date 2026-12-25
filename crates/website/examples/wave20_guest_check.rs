//! Wave 20 lane B: website live guest paths (fixture + evidence).
//!
//! Browser constraint: no Chrome/Edge process and no CDP port was
//! listening in this environment (probed 2026-12-24), and the
//! one-browser rule forbids launching a second browser, so NO live
//! guest turn is claimed. Reachable guest surfaces were read as
//! page text only (duck.ai, gemmaai.online/chat both reachable,
//! JS-shell text only — no composer/DOM proof, no chat POST sent,
//! no challenge touched). This binary proves the native CDP
//! fixture layer and the monitor cycle against recorded evidence:
//! Duck.ai's live challenge wording previously matched no gate
//! phrase (only the post-send HTTP 418 was caught); it now
//! classifies as a challenge at every layer before dispatch.
//!
//! Run: cargo run -j2 -p unified-website --example wave20_guest_check

use std::io::Cursor;
use unified_website::accounts::{classify_gate_banner, BannerEvidence, GateClassification};
use unified_website::browser_use::{CdpBrowserDriver, TabSelector};
use unified_website::cdp_wire::{
    parse_http_response, validate_handshake, websocket_accept, WsEvent, WsFrameDecoder,
};
use unified_website::drivers::{classify_site_stop_error_text, descriptors, dispatch_gate, AgentSiteStop};
use unified_website::maps::builtin_selector_map;
use unified_website::one_browser::{classify_page, tab_matches_site, PageSignals, PageState};

const DUCK_CHALLENGE: &str = "Unfortunately, bots use DuckDuckGo too. Please complete the \
    following challenge to confirm this prompt was made by a human. Select all squares";

fn main() {
    let mut checks: Vec<(String, bool)> = Vec::new();
    let mut check = |name: &str, ok: bool| checks.push((name.to_string(), ok));

    // Guest dispatch: only Duck/Gemma mapped guest; rest fail closed.
    for d in descriptors() {
        let expect_ok = matches!(d.id, "duckai" | "gemma");
        check(&format!("dispatch_guest:{}", d.id), dispatch_gate(d.id, false).is_ok() == expect_ok);
        check(&format!("live_verified_false:{}", d.id), !d.live_verified);
        check(&format!("builtin_map:{}", d.id), builtin_selector_map(d.id).is_some() == expect_ok);
    }
    // Mapping pins (MaxRouter verbatim).
    let duck = builtin_selector_map("duckai").unwrap();
    check("duck_composer", duck.composer == "textarea[name=\"user-prompt\"]");
    check("duck_send", duck.send == "button[aria-label=\"Send\"]");
    let gemma = builtin_selector_map("gemma").unwrap();
    check("gemma_send", gemma.send == "button[aria-label=\"Send message\"]");
    check("gemma_no_error_selector", gemma.error.is_none());

    // Monitor cycle: recorded Duck challenge now caught pre-dispatch.
    let banner = BannerEvidence::new(DUCK_CHALLENGE, vec![]);
    check(
        "duck_challenge_banner",
        classify_gate_banner("duckai", &banner).unwrap() == GateClassification::VerificationNeeded,
    );
    check(
        "duck_challenge_error_text",
        classify_site_stop_error_text(DUCK_CHALLENGE) == Some(AgentSiteStop::Challenge),
    );
    let signals = PageSignals {
        url: "https://duck.ai/".into(),
        title: "Duck.ai".into(),
        visible_text: DUCK_CHALLENGE.into(),
        composer_visible: Some(false),
        ..Default::default()
    };
    check("duck_challenge_page", classify_page("duckai", &signals).state == PageState::SecurityVerification);
    // Honest limit: page text alone beside a usable composer does
    // not wall (chat may quote it); the structural banner layer is
    // the pre-dispatch wall.
    let signals = PageSignals { composer_visible: Some(true), ..signals };
    check("duck_text_with_composer_not_walled", classify_page("duckai", &signals).state == PageState::Ready);
    // Gemma guest-quota banner still exact; welcome text still clear.
    let quota = BannerEvidence::new(
        "Guest quota exceeded. Please sign in to continue. Continue with Google",
        vec!["Continue with Google".into()],
    );
    check("gemma_quota_banner", classify_gate_banner("gemma", &quota).unwrap() == GateClassification::GuestQuota);
    check(
        "welcome_clear",
        classify_gate_banner("duckai", &BannerEvidence::new("Welcome back", vec![])).unwrap()
            == GateClassification::Clear,
    );

    // One-browser tab identity: exact/subdomain only.
    check("tab_duck_exact", tab_matches_site("https://duck.ai/", "duckai"));
    check("tab_duck_lookalike_refused", !tab_matches_site("https://duck.ai.evil.com/", "duckai"));
    check("tab_gemma_http_refused", !tab_matches_site("http://gemmaai.online/chat", "gemma"));

    // Native CDP fixture wire.
    let key = "dGhlIHNhbXBsZSBub25jZQ==";
    let head = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n",
        websocket_accept(key)
    );
    check("ws_handshake", validate_handshake(&head, key).is_ok());
    let mut decoder = WsFrameDecoder::new();
    check(
        "ws_fragment",
        decoder.next_event(&mut Cursor::new(vec![0x01, 0x02, b'h', b'i', 0x80, 0x01, b'!'])).unwrap()
            == WsEvent::Text("hi!".into()),
    );
    check(
        "http_chunked",
        parse_http_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n[]\r\n0\r\n\r\n")
            .map(|(_, b)| b).unwrap() == "[]",
    );
    // Real-tab CDP against a closed loopback port fails closed.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    check(
        "cdp_closed_port_fail_closed",
        CdpBrowserDriver::attach_existing_tab(closed, &TabSelector::FirstPage)
            .err().is_some_and(|e| e.contains("BROWSER_UNAVAILABLE")),
    );

    let all_ok = checks.iter().all(|(_, ok)| *ok);
    println!("{}", serde_json::to_string_pretty(&serde_json::json!({
        "scenario": "wave20 lane B website guest paths: fixture CDP + evidence monitor cycle, no browser launched",
        "live_proof": {
            "attempted": false,
            "blocker": "no browser already open on CDP (no Chrome/Edge process, no CDP port listening, probed 2026-12-24); one-browser rule forbids a second browser",
            "guest_surface_text_read": "duck.ai and gemmaai.online/chat reachable as page text (JS shell only); no DOM/composer proof, no chat POST, no challenge interaction",
            "live_verified": false,
        },
        "monitor_cycle": "Duck challenge wording from evidence/website-chat matched no gate phrase before wave20 (only post-send HTTP 418 caught); now caught by JS banner scan (strong phrase, no action label needed), accounts classifier, error-text classifier, and page classifier",
        "checks": checks.iter().map(|(n, ok)| serde_json::json!({"name": n, "ok": ok})).collect::<Vec<_>>(),
        "all_ok": all_ok,
    })).unwrap());
    std::process::exit(if all_ok { 0 } else { 1 });
}
