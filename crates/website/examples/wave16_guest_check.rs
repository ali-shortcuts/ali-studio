//! Wave 16 website guest / fail-closed check (local only).
//!
//! Live guest proof was attempted only if a browser was already
//! open on CDP in this environment (one-browser rule: never
//! launch a second browser). Lane probe 2026-12-22: no
//! Chrome/Edge process and no CDP port listening, so NO live
//! proof is claimed and no browser was launched; guest chat
//! remains unproven live. This binary opens no browser and
//! makes no network request; it asserts the fixture-proven
//! wave-16 table instead: strict CDP wire framing, one-tab
//! planning, drift/gate refusal, clean model names, and
//! exactly-once bounds.
//!
//! Run: cargo run -j2 -p unified-website --example wave16_guest_check

use unified_website::cdp_wire::{
    parse_http_response, validate_handshake, websocket_accept, WsEvent, WsFrameDecoder,
};
use unified_website::drivers::{descriptors, dispatch_gate};
use unified_website::maps::validate_selector_syntax;
use unified_website::model_display::display_name;
use unified_website::one_browser::{create_tab, parse_browser_version, tab_matches_site};
use std::io::Cursor;

fn main() {
    let mut checks: Vec<(String, bool)> = Vec::new();
    let mut check = |name: &str, ok: bool| checks.push((name.to_string(), ok));

    for d in descriptors() {
        let expect_ok = matches!(d.id, "duckai" | "gemma");
        check(
            &format!("dispatch_guest:{}", d.id),
            dispatch_gate(d.id, false).is_ok() == expect_ok,
        );
        check(&format!("live_verified_false:{}", d.id), !d.live_verified);
    }

    // CDP wire: handshake accept verified, status 1010 refused.
    let key = "dGhlIHNhbXBsZSBub25jZQ==";
    let head = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n",
        websocket_accept(key)
    );
    check("ws_handshake_accept", validate_handshake(&head, key).is_ok());
    check(
        "ws_handshake_1010_refused",
        validate_handshake(&head.replace("101 Switching", "1010 Switching"), key).is_err(),
    );
    // Masked server frame refused; fragmented text reassembled.
    let mut decoder = WsFrameDecoder::new();
    check(
        "ws_masked_server_frame_refused",
        decoder.next_event(&mut Cursor::new(vec![0x81, 0x80, 1, 2, 3, 4])).is_err(),
    );
    let mut decoder = WsFrameDecoder::new();
    let wire = vec![0x01, 0x02, b'h', b'i', 0x80, 0x01, b'!'];
    check(
        "ws_fragment_reassembled",
        decoder.next_event(&mut Cursor::new(wire)).unwrap() == WsEvent::Text("hi!".into()),
    );
    // HTTP framing smuggling shapes refused.
    check(
        "http_conflicting_content_length_refused",
        parse_http_response(
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 3\r\n\r\n[]x",
        )
        .is_err(),
    );
    check(
        "http_chunked_ok",
        parse_http_response(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n[]\r\n0\r\n\r\n",
        )
        .map(|(_, body)| body)
        .unwrap()
            == "[]",
    );

    // One-browser identity: strict tab authority, browser
    // identity, and tab creation restricted to reviewed sites.
    check("tab_exact_host", tab_matches_site("https://duck.ai/", "duckai"));
    check(
        "tab_double_port_refused",
        !tab_matches_site("https://duck.ai:443:443/", "duckai"),
    );
    check(
        "browser_spoof_refused",
        parse_browser_version(r#"{"Browser":"NotChromeEvil/1.0"}"#).is_err(),
    );
    check(
        "create_tab_arbitrary_url_refused",
        create_tab(9, "javascript:alert(1)").is_err(),
    );

    // Drift/gates: credential-surface selectors refused.
    check(
        "credential_selector_refused",
        validate_selector_syntax("composer", "input[type=\"hidden\"]").is_err(),
    );
    check(
        "reviewed_selector_ok",
        validate_selector_syntax("composer", "textarea").is_ok(),
    );

    // Clean names: secret-shaped labels never render.
    let name = display_name(
        "gemma",
        Some("sk-proj-abcdefghijklmnopqrstuvwxyz0123456789"),
        None,
    );
    check("secret_label_never_renders", !name.contains("sk-proj"));

    let all_ok = checks.iter().all(|(_, ok)| *ok);
    let out = serde_json::json!({
        "scenario": "wave16 website guest + fail-closed (fixture-proven, no browser, no network)",
        "live_proof": {
            "attempted": false,
            "blocker": "no browser already open on CDP in this environment (no Chrome/Edge process; no CDP port listening); one-browser rule forbids launching a second browser, so live guest proof remains unproven",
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
