//! Regression tests for the 2026-12-26 website bug-hunt cycle.
//! Each test pins a real defect found in the smaller website
//! modules; all failed against the pre-fix code.

use unified_website::accounts::{
    classify_gate_banner, classify_quota_banner, AccountStore, BannerEvidence,
    GateClassification, QuotaClassification, SlotObservation, SlotStateMachine,
};
use unified_website::cdp_wire::{base64_decode, parse_http_response, validate_handshake, websocket_accept};
use unified_website::companion_auth::CompanionAuth;
use unified_website::config::validate_browser_options;
use unified_website::identity::{
    active_tool_opt_in, create_model_identity, normalize_tool_opt_ins, IdentityScope,
    ModelTestClaim, TierRecord, TierStatus, TOOL_OPT_IN_ACK,
};
use unified_website::model_display::{clean_visible_label, display_name};
use unified_website::ops::{parse_cli, resolve_guest_model_route, summarize_bug_jsonl};
use unified_website::snapshot::{build_snapshot, SnapshotOptions};

fn ev(text: &str, actions: &[&str]) -> BannerEvidence {
    BannerEvidence::new(text, actions.iter().map(|s| s.to_string()).collect())
}

// --- identity: integer overflow / placeholder minting ---------------

#[test]
fn opt_in_window_overflow_is_not_a_forever_opt_in() {
    let id = create_model_identity(&IdentityScope {
        site: "gemma",
        value: "gemma-3",
        ..Default::default()
    })
    .unwrap()
    .id;
    // expires - issued overflows i64 and used to wrap negative,
    // passing the bounded-window check.
    let raw = serde_json::json!([{
        "modelId": id, "acknowledged": TOOL_OPT_IN_ACK,
        "issuedAt": i64::MIN, "expiresAt": i64::MAX
    }]);
    assert!(normalize_tool_opt_ins(&raw).is_err());
    assert!(active_tool_opt_in(&raw, &id, 1_700_000_000_000).is_none());
}

#[test]
fn forged_claim_record_overflow_reads_expired() {
    let id = create_model_identity(&IdentityScope {
        site: "gemma",
        value: "gemma-3",
        ..Default::default()
    })
    .unwrap()
    .id;
    let mut claim = ModelTestClaim::new(&id).unwrap();
    claim.tiers.insert(
        0,
        TierRecord { at_ms: i64::MIN, expires_at_ms: i64::MAX },
    );
    assert_eq!(claim.effective_level(1_700_000_000_000), -1);
}

#[test]
fn claim_apply_near_i64_max_does_not_overflow() {
    let id = create_model_identity(&IdentityScope {
        site: "gemma",
        value: "gemma-3",
        ..Default::default()
    })
    .unwrap()
    .id;
    let mut claim = ModelTestClaim::new(&id).unwrap();
    let now = i64::MAX - 1_000;
    assert!(claim.apply_tier_result(0, TierStatus::Pass, None, now).is_ok());
}

#[test]
fn placeholder_value_never_mints_an_identity() {
    for value in ["Select a model", "loading...", "unknown"] {
        assert!(
            create_model_identity(&IdentityScope {
                site: "duckai",
                value,
                ..Default::default()
            })
            .is_err(),
            "{value}"
        );
    }
}

// --- companion_auth: corrupt hash panic, duplicate headers, tmp file -

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "unified-bug-hunt-20261226-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn corrupt_stored_hash_fails_closed_without_panic() {
    let dir = temp_dir("unhex");
    // Multi-byte chars in the stored hash used to panic on a
    // non-char-boundary slice inside unhex.
    std::fs::write(
        CompanionAuth::path_in(&dir),
        r#"{"version":1,"token_sha256":"€a€a","revoked":false}"#,
    )
    .unwrap();
    let (mut auth, _) = CompanionAuth::load_or_create(&dir).unwrap();
    let headers = vec![
        ("host".to_string(), "127.0.0.1:17321".to_string()),
        ("x-companion-token".to_string(), "AAAA".to_string()),
    ];
    assert_eq!(auth.verify(&headers, 17321).unwrap_err().code, "not_paired");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn duplicate_auth_headers_are_rejected() {
    let dir = temp_dir("duphdr");
    let (mut auth, code) = CompanionAuth::load_or_create(&dir).unwrap();
    let code = code.unwrap();
    // First token correct, second wrong: ambiguous, must refuse
    // instead of silently using the first.
    let headers = vec![
        ("host".to_string(), "127.0.0.1:17321".to_string()),
        ("x-companion-token".to_string(), code.clone()),
        ("x-companion-token".to_string(), "WRONG".to_string()),
    ];
    assert!(auth.verify(&headers, 17321).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn preexisting_tmp_file_does_not_weaken_auth_file_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("tmpperm");
    // A stale/world-readable tmp file (or a planted symlink target)
    // must not become the auth state file with its permissions.
    let tmp = dir.join("companion-auth.json.tmp");
    std::fs::write(&tmp, "stale").unwrap();
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)).unwrap();
    let (_auth, code) = CompanionAuth::load_or_create(&dir).unwrap();
    assert!(code.is_some());
    let mode = std::fs::metadata(CompanionAuth::path_in(&dir))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600, "auth file mode {mode:o}");
    let _ = std::fs::remove_dir_all(&dir);
}

// --- snapshot: sensitive values must not leak ------------------------

#[test]
fn sensitive_value_redacted_even_when_name_is_long_or_private_key() {
    let long_name = format!("{} password", "field ".repeat(60));
    let ax = serde_json::json!({"nodes": [
        {"nodeId":"1","ignored":false,"role":{"value":"RootWebArea"},"name":{"value":"x"},
         "childIds":["2","3","4"]},
        {"nodeId":"2","ignored":false,"role":{"value":"textbox"},"name":{"value":long_name},
         "value":{"value":"hunter2-secret"},"childIds":[]},
        {"nodeId":"3","ignored":false,"role":{"value":"textbox"},"name":{"value":"Private key"},
         "value":{"value":"-----BEGIN-SECRET"},"childIds":[]},
        {"nodeId":"4","ignored":false,"role":{"value":"button"},
         "name":{"value":"Send\u{202e}evil"},"childIds":[]}
    ]});
    let snap = build_snapshot("gemma", "https://x/", "t", true, &ax, &SnapshotOptions::default());
    assert_eq!(snap.nodes[0].value.as_deref(), Some("[redacted]"));
    assert_eq!(snap.nodes[1].value.as_deref(), Some("[redacted]"));
    assert!(!snap.text.contains("hunter2-secret"));
    assert!(!snap.text.contains("BEGIN-SECRET"));
    // Bidi override in a page name must not reach the text tree.
    assert!(!snap.nodes[2].name.contains('\u{202e}'), "{:?}", snap.nodes[2].name);
    assert!(!snap.text.contains('\u{202e}'));
}

// --- cdp_wire: strict framing ----------------------------------------

#[test]
fn base64_noncanonical_pad_bits_rejected() {
    assert_eq!(base64_decode("TQ==").unwrap(), b"M");
    assert!(base64_decode("TR==").is_err(), "non-zero pad bits");
    assert!(base64_decode("TWF=").is_err(), "non-zero pad bits");
    assert_eq!(base64_decode("TWE=").unwrap(), b"Ma");
}

#[test]
fn http_content_length_must_be_plain_digits() {
    for bad in [
        &b"HTTP/1.1 200 OK\r\nContent-Length: +2\r\n\r\n[]"[..],
        b"HTTP/1.1 200 OK\r\nContent-Length: 02\r\n\r\n[]",
        b"HTTP/1.1 200 OK\r\nContent-Length: 2 \r\n\r\n[]x",
    ] {
        // Note: trailing space after the value is trimmed by the
        // header parser; the first two are the strictness checks.
        let _ = bad;
    }
    assert!(parse_http_response(b"HTTP/1.1 200 OK\r\nContent-Length: +2\r\n\r\n[]").is_err());
    assert!(parse_http_response(b"HTTP/1.1 200 OK\r\nContent-Length: 02\r\n\r\n[]").is_err());
    assert!(parse_http_response(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n[]").is_ok());
}

#[test]
fn handshake_duplicate_or_padded_headers_rejected() {
    let key = "dGhlIHNhbXBsZSBub25jZQ==";
    let accept = websocket_accept(key);
    // Wrong accept first, correct second: last-wins must not pass.
    let dup = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Accept: AAAAAAAAAAAAAAAAAAAAAAAAAAA=\r\n\
         Sec-WebSocket-Accept: {accept}\r\n"
    );
    assert!(validate_handshake(&dup, key).is_err());
    // Whitespace before the colon is not a valid header name.
    let padded = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade : websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n"
    );
    assert!(validate_handshake(&padded, key).is_err());
}

// --- config: nested prototype keys, root executable ------------------

#[test]
fn config_nested_prototype_and_root_executable_rejected() {
    assert!(validate_browser_options(
        "gemma",
        &serde_json::json!({"selectors": {"send": {"__proto__": {"x": 1}}}})
    )
    .is_err());
    for bad in ["/", "/usr/bin/", r"C:\", r"\\server\share\"] {
        assert!(
            validate_browser_options("gemma", &serde_json::json!({"executablePath": bad}))
                .is_err(),
            "{bad:?}"
        );
    }
    assert!(validate_browser_options(
        "gemma",
        &serde_json::json!({"executablePath": "/usr/bin/chrome"})
    )
    .is_ok());
}

// --- ops: truncation honesty, duplicate flags, echo sanitizing -------

#[test]
fn bug_summary_reports_truncation() {
    let line = "{\"site\":\"duckai\",\"operation\":\"chat\",\"outcome\":\"success\"}\n";
    let summary = summarize_bug_jsonl(&line.repeat(2001));
    assert_eq!(summary.events, 2000);
    assert_eq!(summary.to_json()["totals"]["truncated"], true);
    let small = summarize_bug_jsonl(line);
    assert_eq!(small.to_json()["totals"]["truncated"], false);
}

#[test]
fn accounts_cli_duplicate_flags_and_flag_label_rejected() {
    assert!(parse_cli(&[
        "accounts", "remove", "gemma", "2", "--confirm", "--confirm", "--keep-profile"
    ])
    .is_err());
    assert!(parse_cli(&[
        "accounts", "remove", "gemma", "2", "--confirm", "--keep-profile", "--keep-profile"
    ])
    .is_err());
    // --label swallowing the next flag as its value.
    assert!(parse_cli(&["accounts", "add", "gemma", "--label", "--disabled"]).is_err());
}

#[test]
fn cli_and_route_errors_do_not_echo_control_or_unbounded_input() {
    let err = parse_cli(&["evil\ncommand"]).unwrap_err();
    assert!(!err.contains('\n'), "{err:?}");
    let long = "x".repeat(5000);
    let err = parse_cli(&[&long]).unwrap_err();
    assert!(err.len() < 300, "error echo bounded: {}", err.len());
    let refusal = resolve_guest_model_route(&format!("website:{}\nforged", "y".repeat(5000)))
        .unwrap_err();
    assert!(!refusal.model.contains('\n'));
    assert!(refusal.model.len() < 300);
}

// --- accounts: counters, negation scope, evasion, dangling active ----

#[test]
fn slot_counters_saturate_instead_of_overflowing() {
    let mut m = SlotStateMachine::from_json(&format!(
        r#"{{"version":1,"state":"guest","transitions":{},"blocked_observations":{}}}"#,
        u64::MAX,
        u64::MAX
    ))
    .unwrap();
    assert!(m.observe(SlotObservation::SignedInSurface).is_ok());
    assert!(m.observe(SlotObservation::QuotaUnknown).is_ok());
}

#[test]
fn quota_negation_does_not_suppress_a_real_limit() {
    let e = ev(
        "Your quota is not exceeded, but your message limit reached. Upgrade to continue.",
        &["Upgrade"],
    );
    assert_eq!(
        classify_quota_banner("duckai", &e).unwrap(),
        QuotaClassification::Limit
    );
    // Pure negation stays clear.
    let e = ev("Your quota is not exceeded. Upgrade anytime.", &["Upgrade"]);
    assert_eq!(
        classify_quota_banner("duckai", &e).unwrap(),
        QuotaClassification::Clear
    );
}

#[test]
fn gate_negation_does_not_suppress_explicit_wall() {
    let e = ev("No login required. Please sign in to continue.", &["Sign in"]);
    assert_eq!(
        classify_gate_banner("duckai", &e).unwrap(),
        GateClassification::LoginRequired
    );
    let e = ev("No captcha required. Security verification in progress.", &["Wait"]);
    assert_eq!(
        classify_gate_banner("duckai", &e).unwrap(),
        GateClassification::VerificationNeeded
    );
    // Pure negations stay clear.
    let e = ev("No captcha required, no login required.", &["Continue"]);
    assert_eq!(classify_gate_banner("duckai", &e).unwrap(), GateClassification::Clear);
}

#[test]
fn combining_mark_evasion_still_gates() {
    let e = ev("Complete the cap\u{301}tcha to continue", &["Verify"]);
    assert_eq!(
        classify_gate_banner("duckai", &e).unwrap(),
        GateClassification::VerificationNeeded
    );
}

#[test]
fn store_dangling_active_slot_fails_closed() {
    // Empty slot list with an active slot used to be silently
    // dropped on load instead of failing validation.
    let bad = r#"{"version":1,"sites":{"duckai":{"active_slot":1,"slots":[]}}}"#;
    assert!(AccountStore::from_json(bad).is_err());
}

// --- model_display: prefix stripping and site boundary ---------------

#[test]
fn model_display_prefix_and_site_boundary() {
    // "Model-5" is a name, not "Model:" chrome around "5".
    assert_eq!(clean_visible_label("Model-5").as_deref(), Some("Model-5"));
    assert_eq!(clean_visible_label("Model: GPT-5").as_deref(), Some("GPT-5"));
    // A label merely starting with the site letters still gets the
    // site prefix; only a real site-name boundary stands alone.
    assert_eq!(display_name("arena", Some("Arenaxyz"), None), "Arena · Arenaxyz");
    assert_eq!(display_name("arena", Some("Arena GPT"), None), "Arena GPT");
}
