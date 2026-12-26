//! Regression tests, bug-hunt cycle 2026-12-26 (core validate /
//! options / prompt_versions / net / encoded_text / archive_safety).

use unified_core::archive_safety::validate_archive_entry_path;
use unified_core::encoded_text::{dw, dwords};
use unified_core::net::{classify_error_text, classify_io_error, NetErrorClass};
use unified_core::options::{diff_from_defaults, validate_options, OptValue};
use unified_core::prompt_versions::PromptRegistry;
use unified_core::validate::{validate_config, validate_http_url};
use unified_core::{Config, ProviderConfig};

fn provider(id: &str) -> ProviderConfig {
    ProviderConfig {
        id: id.to_string(),
        kind: "openai".to_string(),
        base_url: "https://api.example.com/v1".to_string(),
        api_key_env: None,
        models: vec!["model-1".to_string()],
        priority: 100,
        enabled: true,
    }
}

fn codes(config: &Config) -> Vec<String> {
    validate_config(config).into_iter().map(|p| p.code).collect()
}

#[test]
fn punctuation_only_provider_ids_and_unbounded_fields_refuse() {
    for bad in [".", "-", "..", "---", "-._", ".hidden-", "a..b"] {
        let config = Config { providers: vec![provider(bad)], ..Config::default() };
        assert!(
            codes(&config).iter().any(|c| c == "INVALID_PROVIDER_ID"),
            "id {bad:?} must refuse: {:?}",
            codes(&config)
        );
    }
    // A model name / env name of unbounded length is a paste error,
    // not a model: refuse instead of carrying it into requests/logs.
    let mut p = provider("ok");
    p.models = vec!["m".repeat(600)];
    p.api_key_env = Some("A".repeat(300));
    let config = Config { providers: vec![p], ..Config::default() };
    let got = codes(&config);
    assert!(got.iter().any(|c| c == "INVALID_MODEL_NAME"), "{got:?}");
    assert!(got.iter().any(|c| c == "INVALID_API_KEY_ENV"), "{got:?}");
}

#[test]
fn url_shape_rejects_raw_unsafe_chars_and_bad_percent() {
    for bad in [
        "https://example.com/%zz",
        "https://example.com/%2",
        "https://example.com/a\"b",
        "https://example.com/<script>",
        "https://example.com/a|b",
        "https://example.com/a^b",
        "https://example.com/a`b",
        "https://example.com/{x}",
    ] {
        assert!(validate_http_url(bad).is_err(), "{bad}");
    }
    for good in [
        "https://example.com/a%20b?x=%2F#frag",
        "https://example.com/path_(ok)-1.2~x",
        "HTTPS://EXAMPLE.COM/Path",
    ] {
        assert!(validate_http_url(good).is_ok(), "{good}");
    }
}

#[test]
fn tls_padded_paths_and_trailing_dot_duplicate_hosts_flag() {
    let mut config = Config::default();
    config.tls.enabled = true;
    config.tls.cert_path = Some(" cert.pem ".to_string());
    config.tls.key_path = Some("key.pem".to_string());
    assert!(
        codes(&config).iter().any(|c| c == "TLS_PADDED_PATH"),
        "{:?}",
        codes(&config)
    );

    let mut config = Config::default();
    config.tls.enabled = true;
    config.tls.self_signed = true;
    config.tls.hosts = vec!["example.com".into(), "EXAMPLE.com.".into()];
    assert!(
        codes(&config).iter().any(|c| c == "TLS_DUPLICATE_HOST"),
        "{:?}",
        codes(&config)
    );
}

#[test]
fn options_url_values_must_be_real_urls() {
    let pairs = |v: &str| vec![("monitor.webhook_url".to_string(), OptValue::Text(v.into()))];
    for bad in [
        "http://",
        "http:// user:pass@example.com/hook",
        "https://user:pass@example.com/hook",
        " https://example.com/hook ",
        "https://example.com/%zz",
        "http://999.1.1.1/hook",
    ] {
        assert!(validate_options(&pairs(bad)).is_err(), "{bad}");
    }
    // Scheme case is not significant in a URL.
    assert!(validate_options(&pairs("HTTPS://example.com/hook")).is_ok());
}

#[test]
fn options_auth_contradiction_and_error_echo_safety() {
    // require_auth with auth_mode "none" can never authenticate:
    // a dead/inconsistent combination, like the other cross rules.
    let err = validate_options(&[
        ("security.require_auth".to_string(), OptValue::Bool(true)),
        ("security.auth_mode".to_string(), OptValue::Text("none".into())),
    ]);
    assert!(err.is_err(), "{err:?}");

    // Unknown ids / bad choices are echoed into error strings that
    // land in logs and the monitor: no raw control chars, no
    // unbounded echo of a pasted secret-shaped value.
    let err = validate_options(&[(
        "bogus\n[ERROR] forged".to_string(),
        OptValue::Bool(true),
    )])
    .unwrap_err()
    .join("\n");
    assert!(!err.contains("[ERROR] forged"), "{err}");
    let long = "x".repeat(500);
    let err = validate_options(&[(
        "config.log_level".to_string(),
        OptValue::Text(long.clone()),
    )])
    .unwrap_err()
    .join("\n");
    assert!(!err.contains(&long), "error echoes unbounded value");
}

#[test]
fn options_diff_redacts_unknown_keys_and_as_i64_rejects_non_finite() {
    let mut map = diff_from_defaults(&Default::default());
    assert!(map.is_empty());
    let mut custom = unified_core::options::defaults();
    custom.insert(
        "future.secret_token".to_string(),
        OptValue::Text("sk-live-value".into()),
    );
    map = diff_from_defaults(&custom);
    assert!(
        map.iter().all(|(_, v)| v.as_text() != Some("sk-live-value")),
        "{map:?}"
    );
    assert_eq!(OptValue::Float(f64::NAN).as_i64(), None);
    assert_eq!(OptValue::Float(f64::INFINITY).as_i64(), None);
    assert_eq!(OptValue::Float(1e30).as_i64(), None);
    assert_eq!(OptValue::Float(3.9).as_i64(), Some(3));
}

#[test]
fn prompt_names_must_be_real_names() {
    let mut reg = PromptRegistry::new();
    for bad in [".", "..", "/", "a//b", "a/./b", "-x", "x-", "x.", ".x", "a/../b"] {
        assert!(reg.register(bad, "text", 1).is_err(), "name {bad:?}");
    }
    assert!(reg.register("system/main-v2", "text", 1).is_ok());
    let v = reg.register("system", "text", 1).unwrap();
    assert!(reg.set_label("system", ".", &v.hash, 2).is_err());
}

#[test]
fn prompt_registry_rejects_absurd_version_and_broken_path() {
    // A hand-edited version near u64::MAX passed verify(), then the
    // next register() overflowed (panic in debug, wrap in release).
    let mut reg = PromptRegistry::new();
    reg.register("system", "hello", 1).unwrap();
    let json = reg.to_json().unwrap().replace(
        "\"version\": 1",
        "\"version\": 18446744073709551615",
    );
    assert!(PromptRegistry::from_json(&json).is_err());

    // load_or_empty: a directory (or broken symlink) at the path is
    // a present-but-broken registry, not a first run.
    let dir = std::env::temp_dir().join(format!(
        "ali-core-bughunt-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("prompts.json")).unwrap();
    assert!(PromptRegistry::load_or_empty(&dir.join("prompts.json")).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            dir.join("missing-target.json"),
            dir.join("broken.json"),
        )
        .unwrap();
        assert!(PromptRegistry::load_or_empty(&dir.join("broken.json")).is_err());
    }
    assert!(PromptRegistry::load_or_empty(&dir.join("absent.json")).is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn net_text_scan_and_phrase_boundaries() {
    // A junk/unknown first "(os error ...)" must not hide the real
    // code later in the wrapped message.
    assert_eq!(
        classify_error_text("wrapper (os error abc) then Connection refused (os error 111)"),
        Some(NetErrorClass::Refused)
    );
    assert_eq!(
        classify_error_text("outer (os error 9999) inner (os error 110)"),
        Some(NetErrorClass::Timeout)
    );
    // Config text is not an error: "timeout_ms" is a field name and
    // "refused its" is not the Winsock refusal phrase.
    assert_eq!(classify_error_text("timeout_ms=5000 configured"), None);
    assert_eq!(
        classify_error_text("the server refused its quota request"),
        None
    );
    assert_eq!(
        classify_error_text("request timeout after 5s"),
        Some(NetErrorClass::Timeout)
    );
}

#[cfg(target_os = "linux")]
#[test]
fn net_io_raw_codes_are_platform_exact() {
    // On Linux 35=EDEADLK, 36=ENAMETOOLONG, 37=ENOLCK: the merged
    // macOS values must not turn them into WouldBlock (timeout-like).
    for code in [35, 36, 37] {
        let err = std::io::Error::from_raw_os_error(code);
        assert_ne!(
            classify_io_error(&err),
            NetErrorClass::WouldBlock,
            "linux errno {code}"
        );
    }
    let err = std::io::Error::from_raw_os_error(111);
    assert_eq!(classify_io_error(&err), NetErrorClass::Refused);
}

#[test]
fn encoded_text_invalid_tables_fail_closed() {
    // A typo'd table entry must decode to nothing, not to a garbage
    // keyword that silently never (or wrongly) matches content.
    assert_eq!(dw("zz"), "");
    assert_eq!(dw("abc"), ""); // odd length
    assert_eq!(dw(""), "");
    assert!(dwords("zz").is_empty());
    assert!(dwords("").is_empty());
}

#[test]
fn archive_entry_total_path_length_capped() {
    let deep = vec!["a".repeat(200); 40].join("/");
    assert!(validate_archive_entry_path(&deep).is_err());
    assert!(validate_archive_entry_path("media/ok.mp4").is_ok());
}
